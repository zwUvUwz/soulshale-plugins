//! `/jui` (`/jukeboxui`, `/music`) command tree, permissions, and tab completion.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};

use crate::JukeBoxUi;
use crate::gui::open_music_gui;
use crate::noteblock::{self, AudioResult};
use crate::runtime::RuntimeState;
use crate::songs;
use crate::text::to_text;

/// Permission node to use `/music` and open the GUI.
pub const PERM_COMMAND: &str = "jukeboxui.command";
/// Permission node for admin actions.
pub const PERM_ADMIN: &str = "jukeboxui.admin";
/// Permission node for `/music reload`.
pub const PERM_RELOAD: &str = "jukeboxui.reload";
/// Permission node to control other players' music.
pub const PERM_OTHERS: &str = "jukeboxui.others";

/// Core permission nodes registered by `jukeboxui`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    (PERM_COMMAND, PermissionDefault::True),
    (PERM_ADMIN, PermissionDefault::Op),
    (PERM_RELOAD, PermissionDefault::Op),
    (PERM_OTHERS, PermissionDefault::Op),
    ("jukeboxui.random", PermissionDefault::True),
    ("jukeboxui.radio", PermissionDefault::True),
    ("jukeboxui.favorites", PermissionDefault::True),
    ("jukeboxui.particles", PermissionDefault::True),
    ("jukeboxui.play-on-join", PermissionDefault::True),
    ("jukeboxui.shuffle", PermissionDefault::True),
    ("jukeboxui.loop", PermissionDefault::True),
    ("jukeboxui.save-datas", PermissionDefault::True),
    ("jukeboxui.command.admin", PermissionDefault::Op),
    ("jukeboxui.adminItem", PermissionDefault::Op),
];

/// Root command label and aliases (matches JukeBox `plugin.yml`).
pub const ROOT_COMMANDS: &[&str] = &["jui", "jukeboxui", "music", "jukebox", "adminmusic", "amusic"];

/// Registers all `jukeboxui` permissions.
pub fn register_permissions(load: &mut Load<JukeBoxUi, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `jukeboxui.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_COMMAND, "Mở giao diện và phát nhạc JukeboxUI", "Open the JukeboxUI music menu", "/jui", 1);
    reg(PERM_ADMIN, "Toàn quyền quản trị JukeboxUI", "Full JukeboxUI administrator access", "/jui", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình và danh sách nhạc", "Reload JukeboxUI config and songs", "/jui", 2);
    reg(PERM_OTHERS, "Điều khiển nhạc của người chơi khác", "Control music for other players", "/jui", 2);
}

/// Registers `/jui`, `/jukeboxui`, and `/music`.
pub fn register_commands(load: &mut Load<JukeBoxUi, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<JukeBoxUi, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<JukeBoxUi, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        Ok(suggest_args(&plugin.state, req.remaining()))
                    })
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("jukeboxui skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, PERM_ADMIN).unwrap_or(false)
        }
        _ => true,
    }
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    match inv.sender() {
        Sender::Player(uuid) => {
            if !has_perm(inv, PERM_COMMAND) {
                let _ = inv.reply(&to_text("§cYou don't have permission."));
                return;
            }
            let st = Arc::clone(state);
            if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(err) = open_music_gui(&st, pctx, uuid, 0, false) {
                    let _ = Player::new(uuid)
                        .send(to_text(&format!("§cFailed to open JukeBox GUI: {err}")));
                }
                Ok(())
            }) {
                let _ = inv.reply(&to_text(&format!("§cFailed to open JukeBox GUI: {e}")));
            }
        }
        _ => {
            let _ = inv.reply(&to_text(&format_status(state)));
        }
    }
}

fn dispatch_command(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    if tokens.is_empty() {
        return format_status(state);
    }

    let bundle = state.bundle();
    let sub = tokens[0].to_ascii_lowercase();

    match sub.as_str() {
        "play" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            if tokens.len() < 2 {
                return "§cUsage: /music play <song|index>".to_owned();
            }
            let query = tokens[1..].join(" ");
            let all = state.songs();
            let Some(song) = songs::find_song(&all, &query) else {
                return format!("§cSong not found: §f{query}");
            };
            match state.play_song(player, song) {
                AudioResult::Ok(()) => {
                    let display = bundle.config.format_song_name(
                        &song.index.to_string(),
                        &song.title,
                        song.author.as_deref(),
                    );
                    let prefix = bundle.messages.get("MUSIC_PLAYING", "§aMusic while playing:");
                    format!("{prefix} §b{display}")
                }
                AudioResult::Unavailable => {
                    "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.".to_owned()
                }
                AudioResult::Failed(code) => {
                    format!("§cFailed to play {} (status {code}).", song.title)
                }
            }
        }
        "stop" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let _ = state.stop_song(player);
            bundle
                .messages
                .get("MUSIC_STOPPED", "§aMusic stopped.")
                .to_owned()
        }
        "pause" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let (paused, res) = state.toggle_pause(player);
            match res {
                AudioResult::Ok(()) => {
                    if paused {
                        "§eMusic paused.".to_owned()
                    } else {
                        "§aMusic resumed.".to_owned()
                    }
                }
                AudioResult::Unavailable => {
                    "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.".to_owned()
                }
                AudioResult::Failed(code) => format!("§cPause/resume failed (status {code})."),
            }
        }
        "next" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let Some((song, res)) = state.play_next(player, false) else {
                return "§cNo songs found in songs/.".to_owned();
            };
            match res {
                AudioResult::Ok(()) => {
                    let display = bundle.config.format_song_name(
                        &song.index.to_string(),
                        &song.title,
                        song.author.as_deref(),
                    );
                    let prefix = bundle.messages.get("MUSIC_PLAYING", "§aMusic while playing:");
                    format!("{prefix} §b{display}")
                }
                AudioResult::Unavailable => {
                    "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.".to_owned()
                }
                AudioResult::Failed(code) => {
                    format!("§cFailed to play {} (status {code}).", song.title)
                }
            }
        }
        "volume" | "vol" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let Some(val_str) = tokens.get(1) else {
                let vol = state.get_prefs(player).volume;
                return format!("§9Music volume : §b{vol}% §7(/music volume <0-100>)");
            };
            let Ok(vol) = val_str.parse::<u8>() else {
                return bundle
                    .messages
                    .get("INVALID_NUMBER", "§cInvalid number.")
                    .to_owned();
            };
            let (clamped, _) = state.set_volume(player, vol);
            format!("§9Music volume : §b{clamped}%")
        }
        "loop" | "repeat" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let next = state.update_prefs(player, |p| {
                p.repeat = !p.repeat;
                p.repeat
            });
            format!(
                "§eLoop mode: {}",
                if next { "§aEnabled" } else { "§cDisabled" }
            )
        }
        "shuffle" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let next = state.update_prefs(player, |p| {
                p.shuffle = !p.shuffle;
                p.shuffle
            });
            format!(
                "§eShuffle mode: {}",
                if next { "§aEnabled" } else { "§cDisabled" }
            )
        }
        "list" => {
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let all = state.songs();
            if all.is_empty() {
                return "§7No .nbs songs found in songs/.".to_owned();
            }
            let mut out = format!("§d=== JukeBox Songs ({}) ===", all.len());
            for song in all.iter().take(25) {
                let author = song
                    .author
                    .as_deref()
                    .map(|a| format!(" §7- {a}"))
                    .unwrap_or_default();
                out.push_str(&format!("\n§e#{:<2} §f{}{author}", song.index, song.title));
            }
            if all.len() > 25 {
                out.push_str(&format!("\n§7... and {} more", all.len() - 25));
            }
            out
        }
        "reload" => {
            if !has_perm(inv, PERM_RELOAD) {
                return "§cYou don't have permission.".to_owned();
            }
            let (fresh, count) = state.reload();
            format!(
                "{} §7(lang={}, songs={}, msgs={})",
                fresh.messages.get("RELOAD_FINISH", "§aReload finished."),
                fresh.config.lang,
                count,
                fresh.messages.len()
            )
        }
        "favorites" | "fav" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let st = Arc::clone(state);
            if let Err(e) = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                let _ = open_music_gui(&st, pctx, player, 0, true);
                Ok(())
            }) {
                return format!("§cFailed to open favorites GUI: {e}");
            }
            String::new()
        }
        "random" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let Some((song, res)) = state.play_random(player) else {
                return "§cNo songs found in songs/.".to_owned();
            };
            match res {
                AudioResult::Ok(()) => {
                    let display = bundle.config.format_song_name(
                        &song.index.to_string(),
                        &song.title,
                        song.author.as_deref(),
                    );
                    let prefix = bundle.messages.get("MUSIC_PLAYING", "§aMusic while playing:");
                    format!("{prefix} §b{display}")
                }
                AudioResult::Unavailable => {
                    "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.".to_owned()
                }
                AudioResult::Failed(code) => {
                    format!("§cFailed to play {} (status {code}).", song.title)
                }
            }
        }
        "prev" | "previous" => {
            let Sender::Player(player) = inv.sender() else {
                return bundle
                    .messages
                    .get("PLAYER", "§cYou must be a player to do this command.")
                    .to_owned();
            };
            if !has_perm(inv, PERM_COMMAND) {
                return "§cYou don't have permission.".to_owned();
            }
            let Some((song, res)) = state.play_prev(player, false) else {
                return "§cNo songs found in songs/.".to_owned();
            };
            match res {
                AudioResult::Ok(()) => {
                    let display = bundle.config.format_song_name(
                        &song.index.to_string(),
                        &song.title,
                        song.author.as_deref(),
                    );
                    let prefix = bundle.messages.get("MUSIC_PLAYING", "§aMusic while playing:");
                    format!("{prefix} §b{display}")
                }
                AudioResult::Unavailable => {
                    "§cNoteBlockLib audio service (noteblocklib.v1) is not loaded.".to_owned()
                }
                AudioResult::Failed(code) => {
                    format!("§cFailed to play {} (status {code}).", song.title)
                }
            }
        }
        "status" => format_status(state),
        "version" | "ver" => format!(
            "§dJukeBoxUI §7(native Rust) v§f{} §7| API §f1.3 §7| Consumer: §f{}",
            env!("CARGO_PKG_VERSION"),
            noteblock::SERVICE_NOTEBLOCKLIB_V1
        ),
        _ => "§eUsage: /music [play <song|index>|stop|pause|prev|next|random|favorites|volume <0-100>|loop|shuffle|list|reload|status|version]".to_owned(),
    }
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    let nbl = match noteblock::active_players() {
        AudioResult::Ok(c) => format!("online (active={c})"),
        AudioResult::Unavailable => "offline".to_owned(),
        AudioResult::Failed(code) => format!("error({code})"),
    };
    format!(
        "§dJukeBoxUI Status §7| lang=§f{} §7| songs=§f{} §7| msgs=§f{} §7| prefs=§f{} §7| open_guis=§f{} §7| noteblocklib=§f{}",
        b.config.lang,
        state.songs().len(),
        b.messages.len(),
        state.prefs.read().len(),
        state.sessions.len(),
        nbl
    )
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let subcommands = [
        "play", "stop", "pause", "prev", "next", "random", "favorites", "volume", "loop",
        "shuffle", "list", "reload", "status", "version",
    ];
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return subcommands
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    if parts[0].eq_ignore_ascii_case("play") {
        let prefix = if remaining.ends_with(' ') {
            ""
        } else {
            parts.last().copied().unwrap_or("")
        }
        .to_ascii_lowercase();
        return state
            .songs()
            .iter()
            .filter(|s| {
                s.key.to_ascii_lowercase().starts_with(&prefix)
                    || s.title.to_ascii_lowercase().starts_with(&prefix)
            })
            .take(20)
            .map(|s| s.key.clone())
            .collect();
    }
    Vec::new()
}
