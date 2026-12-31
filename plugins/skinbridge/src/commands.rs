//! Brigadier command trees (`/skin`, `/skins`, `/skull`, `/skinbridge`), permission checks,
//! and tab completion for SkinBridge.

use std::sync::Arc;

use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::{
    ArgType, Command, Concurrent, Invocation, Load, PermissionDefault, Player, Result, Sender, Text,
};

use crate::SkinBridge;
use crate::config::SkinBridgeConfig;
use crate::engine::SkinEngine;
use crate::model::{
    SkinType, SkinVariant, decode_texture_value, extract_textures_from_properties_json,
    format_abi_uuid, is_skin_url, is_valid_mc_username, now_epoch_secs,
};

/// Admin command name for SkinBridge (clean native name; no `/sr` or `/sb` collision).
pub const ADMIN_ALIASES: &[&str] = &["skinbridge"];

/// Registers all SkinBridge permission nodes with appropriate defaults.
pub fn register_permissions(
    load: &mut Load<SkinBridge, Concurrent>,
    cfg: &SkinBridgeConfig,
) -> Result<()> {
    let player_def = if cfg.skin_without_perm {
        PermissionDefault::True
    } else {
        PermissionDefault::False
    };

    for node in [
        "skinbridge.player",
        "skinbridge.command",
        "skinbridge.command.set",
        "skinbridge.command.set.url",
        "skinbridge.command.clear",
        "skinbridge.command.update",
        "skinbridge.command.search",
        "skinbridge.command.random",
        "skinbridge.command.undo",
        "skinbridge.command.gui",
        "skinbridge.command.skull",
        "skinbridge.ownskin",
    ] {
        load.permission(node, player_def)?;
    }

    for node in [
        "skinbridge.command.skull.other",
        "skinbridge.bypasscooldown",
        "skinbridge.bypassdisabled",
        "skinbridge.admincommand",
        "skinbridge.admincommand.reload",
        "skinbridge.admincommand.status",
        "skinbridge.admincommand.set",
        "skinbridge.admincommand.clear",
        "skinbridge.admincommand.drop",
        "skinbridge.admincommand.purgeolddata",
        "skinbridge.admincommand.applyskin",
        "skinbridge.admincommand.applyskinall",
        "skinbridge.admincommand.props",
        "skinbridge.admincommand.import",
    ] {
        load.permission(node, PermissionDefault::Op)?;
    }
    Ok(())
}

/// Builds the `/skin` Brigadier command tree.
pub fn build_skin_command() -> Command<SkinBridge, Concurrent> {
    Command::<SkinBridge, Concurrent>::literal("skin")
        .executes(|plugin, _ctx, inv| {
            let cfg = plugin.engine.config();
            if !has_player_perm(inv, &cfg, "skinbridge.command") {
                send_prefixed(inv, &cfg, "<red>You do not have permission to use /skin.")?;
                return Ok(0);
            }
            send_multiline(inv, &format_skin_help(&cfg))?;
            Ok(1)
        })
        .then(
            Command::<SkinBridge, Concurrent>::argument("args", ArgType::GreedyString)
                .suggests(|plugin, _ctx, req| Ok(suggest_skin(&plugin.engine, req.remaining())))
                .executes(|plugin, _ctx, inv| {
                    let raw = inv.string("args").unwrap_or("");
                    let tokens = tokenize(raw);
                    handle_skin_command(&plugin.engine, inv, &tokens)
                }),
        )
}

/// Builds the player `/skins [search]` Chest GUI command tree.
pub fn build_skins_gui_command() -> Command<SkinBridge, Concurrent> {
    Command::<SkinBridge, Concurrent>::literal("skins")
        .executes(|plugin, _ctx, inv| {
            let cfg = plugin.engine.config();
            let Sender::Player(player) = inv.sender() else {
                send_prefixed(inv, &cfg, "<red>Only players can open the /skins GUI.")?;
                return Ok(0);
            };
            if !has_player_perm(inv, &cfg, "skinbridge.command.gui") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.gui")?;
                return Ok(0);
            }
            crate::gui::open_for_player(&plugin.engine, &plugin.gui_menus, player, 0, String::new());
            Ok(1)
        })
        .then(
            Command::<SkinBridge, Concurrent>::argument("query", ArgType::GreedyString)
                .executes(|plugin, _ctx, inv| {
                    let cfg = plugin.engine.config();
                    let Sender::Player(player) = inv.sender() else {
                        send_prefixed(inv, &cfg, "<red>Only players can open the /skins GUI.")?;
                        return Ok(0);
                    };
                    if !has_player_perm(inv, &cfg, "skinbridge.command.gui") {
                        send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.gui")?;
                        return Ok(0);
                    }
                    let q = inv.string("query").unwrap_or("").trim().to_owned();
                    crate::gui::open_for_player(&plugin.engine, &plugin.gui_menus, player, 0, q);
                    Ok(1)
                }),
        )
}

/// Builds the `/skull [name|url] [amount]` player command tree.
pub fn build_skull_command() -> Command<SkinBridge, Concurrent> {
    Command::<SkinBridge, Concurrent>::literal("skull")
        .executes(|plugin, _ctx, inv| handle_skull_command(&plugin.engine, inv, &[]))
        .then(
            Command::<SkinBridge, Concurrent>::argument("args", ArgType::GreedyString)
                .suggests(|plugin, _ctx, req| Ok(suggest_skull(&plugin.engine, req.remaining())))
                .executes(|plugin, _ctx, inv| {
                    let raw = inv.string("args").unwrap_or("");
                    let tokens = tokenize(raw);
                    handle_skull_command(&plugin.engine, inv, &tokens)
                }),
        )
}

fn handle_skull_command(
    engine: &Arc<SkinEngine>,
    inv: &Invocation<'_>,
    tokens: &[String],
) -> Result<i32> {
    let cfg = engine.config();
    let Sender::Player(player) = inv.sender() else {
        send_prefixed(inv, &cfg, "<red>Only players can run /skull.")?;
        return Ok(0);
    };
    if !has_player_perm(inv, &cfg, "skinbridge.command.skull") {
        send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.skull")?;
        return Ok(0);
    }
    let self_name = Player::new(player)
        .name()
        .unwrap_or_else(|_| format_abi_uuid(player));
    let target = tokens
        .first()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&self_name);
    let is_other = !target.eq_ignore_ascii_case(&self_name);
    if is_other && !check_sender_perm(inv, "skinbridge.command.skull.other") {
        send_prefixed(
            inv,
            &cfg,
            "<red>Missing permission: skinbridge.command.skull.other",
        )?;
        return Ok(0);
    }
    let amount = match tokens.get(1) {
        Some(raw) => match raw.parse::<u32>() {
            Ok(n) if (1..=64).contains(&n) => n,
            _ => {
                send_prefixed(inv, &cfg, "<red>Amount must be between 1 and 64.")?;
                return Ok(0);
            }
        },
        None => 1,
    };
    let is_url = is_skin_url(target);
    if is_url {
        if !cfg.allow_mineskin_api {
            send_prefixed(inv, &cfg, "<red>URL skin generation (MineSkin API) is disabled.")?;
            return Ok(0);
        }
        if !cfg.is_url_allowed(target) {
            send_prefixed(inv, &cfg, "<red>That image URL domain is not allowed.")?;
            return Ok(0);
        }
    } else if !is_valid_mc_username(target) && engine.find_recommended(target).is_none() {
        send_prefixed(
            inv,
            &cfg,
            &format!("<red>Invalid player or skin name: '{target}'."),
        )?;
        return Ok(0);
    }
    if cfg.is_skin_disabled(target) && !check_sender_perm(inv, "skinbridge.bypassdisabled") {
        send_prefixed(inv, &cfg, &format!("<red>The skin '{target}' is disabled."))?;
        return Ok(0);
    }
    if cfg.skull_get_cooldown_secs > 0 && !has_bypass_cooldown(inv) {
        let rem = engine.check_cooldown(player, "skull");
        if rem > 0 {
            send_prefixed(
                inv,
                &cfg,
                &format!("<red>Please wait <gold>{rem}s</gold> before requesting another skull."),
            )?;
            return Ok(0);
        }
    }
    match engine.give_skull(player, target.to_owned(), amount) {
        Ok(msg) => {
            if cfg.skull_get_cooldown_secs > 0 && !has_bypass_cooldown(inv) {
                engine.apply_cooldown(player, "skull", cfg.skull_get_cooldown_secs);
            }
            send_prefixed(inv, &cfg, &format!("<green>{msg}"))?;
            Ok(1)
        }
        Err(err) => {
            send_prefixed(inv, &cfg, &format!("<red>{err}"))?;
            Ok(0)
        }
    }
}

/// Builds the `/skinbridge` admin Brigadier command tree.
pub fn build_admin_command(alias: &str) -> Command<SkinBridge, Concurrent> {
    Command::<SkinBridge, Concurrent>::literal(alias)
        .requires("skinbridge.admincommand")
        .executes(|plugin, _ctx, inv| {
            let cfg = plugin.engine.config();
            send_multiline(inv, &format_admin_help(&cfg))?;
            Ok(1)
        })
        .then(
            Command::<SkinBridge, Concurrent>::argument("args", ArgType::GreedyString)
                .suggests(|plugin, _ctx, req| Ok(suggest_admin(&plugin.engine, req.remaining())))
                .executes(|plugin, _ctx, inv| {
                    let raw = inv.string("args").unwrap_or("");
                    let tokens = tokenize(raw);
                    handle_admin_command(&plugin.engine, inv, &tokens)
                }),
        )
}

fn handle_skin_command(
    engine: &Arc<SkinEngine>,
    inv: &Invocation<'_>,
    tokens: &[String],
) -> Result<i32> {
    let cfg = engine.config();
    if !has_player_perm(inv, &cfg, "skinbridge.command") {
        send_prefixed(inv, &cfg, "<red>You do not have permission to use /skin.")?;
        return Ok(0);
    }
    let Some(first) = tokens.first().map(String::as_str) else {
        send_multiline(inv, &format_skin_help(&cfg))?;
        return Ok(1);
    };

    if first.eq_ignore_ascii_case("help") {
        send_multiline(inv, &format_skin_help(&cfg))?;
        return Ok(1);
    }

    let Sender::Player(player) = inv.sender() else {
        send_prefixed(
            inv,
            &cfg,
            "<red>Only players can run /skin. Use <gold>/skinbridge set <player> <skin></gold> from console.",
        )?;
        return Ok(0);
    };
    let player_name = Player::new(player)
        .name()
        .unwrap_or_else(|_| format_abi_uuid(player));

    match first.to_ascii_lowercase().as_str() {
        "clear" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.clear") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.clear")?;
                return Ok(0);
            }
            if let Some(wait) = enforce_cooldown(engine, inv, player, &cfg) {
                send_prefixed(
                    inv,
                    &cfg,
                    &format!("<red>Please wait <gold>{wait}s</gold> before changing your skin again."),
                )?;
                return Ok(0);
            }
            match engine.clear_skin(player) {
                Ok(_) => {
                    if !has_bypass_cooldown(inv) {
                        engine.apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
                    }
                    send_prefixed(inv, &cfg, "<green>Your skin has been cleared.")?;
                    Ok(1)
                }
                Err(e) => {
                    send_prefixed(inv, &cfg, &format!("<red>Failed to clear skin: {e}"))?;
                    Ok(0)
                }
            }
        }
        "update" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.update") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.update")?;
                return Ok(0);
            }
            if let Some(wait) = enforce_cooldown(engine, inv, player, &cfg) {
                send_prefixed(
                    inv,
                    &cfg,
                    &format!("<red>Please wait <gold>{wait}s</gold> before updating your skin."),
                )?;
                return Ok(0);
            }
            let target_skin = engine
                .get_assigned_skin_name(player)
                .unwrap_or_else(|| player_name.clone());
            if !has_bypass_cooldown(inv) {
                engine.apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
            }
            match engine.assign_skin(player, player_name, target_skin, None, true, Some(player)) {
                Ok(msg) => {
                    send_prefixed(inv, &cfg, &format!("<green>{msg}"))?;
                    Ok(1)
                }
                Err(e) => {
                    send_prefixed(inv, &cfg, &format!("<red>{e}"))?;
                    Ok(0)
                }
            }
        }
        "url" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.set.url") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.set.url")?;
                return Ok(0);
            }
            let Some(url) = tokens.get(1) else {
                send_prefixed(inv, &cfg, "<red>Usage: /skin url <url> [classic|slim]")?;
                return Ok(0);
            };
            let variant = tokens.get(2).and_then(|v| SkinVariant::parse_opt(v));
            run_player_set_url(engine, inv, &cfg, player, player_name, url, variant)
        }
        "set" => {
            let Some(skin_arg) = tokens.get(1) else {
                send_prefixed(inv, &cfg, "<red>Usage: /skin set <skin|url> [classic|slim]")?;
                return Ok(0);
            };
            let variant = tokens.get(2).and_then(|v| SkinVariant::parse_opt(v));
            if is_skin_url(skin_arg) {
                if !has_player_perm(inv, &cfg, "skinbridge.command.set.url") {
                    send_prefixed(
                        inv,
                        &cfg,
                        "<red>Missing permission: skinbridge.command.set.url",
                    )?;
                    return Ok(0);
                }
                run_player_set_url(engine, inv, &cfg, player, player_name, skin_arg, variant)
            } else {
                run_player_set_name(engine, inv, &cfg, player, player_name, skin_arg, variant)
            }
        }
        "search" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.search") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.search")?;
                return Ok(0);
            }
            let query = tokens.get(1..).map(|s| s.join(" ")).unwrap_or_default();
            if query.trim().is_empty() {
                send_prefixed(inv, &cfg, "<red>Usage: /skin search <query>")?;
                return Ok(0);
            }
            let matches = engine.search_skins(&query, 15);
            if matches.is_empty() {
                send_prefixed(inv, &cfg, &format!("<yellow>No skins found matching '{query}'."))?;
                return Ok(1);
            }
            send_prefixed(
                inv,
                &cfg,
                &format!("<gold>Found {} skin(s) matching '{query}':", matches.len()),
            )?;
            for s in matches {
                let safe_name = s.display_name.replace('<', "\\<").replace('\'', "");
                let safe_cmd = s.display_name.replace('\'', "");
                let line = format!(
                    " <gray>- <click:run_command:'/skin set \"{safe_cmd}\"'><gold>{safe_name}</gold></click> <dark_gray>({})",
                    s.skin_type.as_str()
                );
                inv.reply(&Text::mini(&line))?;
            }
            Ok(1)
        }
        "random" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.random") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.random")?;
                return Ok(0);
            }
            if let Some(wait) = enforce_cooldown(engine, inv, player, &cfg) {
                send_prefixed(
                    inv,
                    &cfg,
                    &format!("<red>Please wait <gold>{wait}s</gold> before changing your skin again."),
                )?;
                return Ok(0);
            }
            let Some(chosen) = engine.pick_random_skin() else {
                send_prefixed(inv, &cfg, "<red>No recommended or cached skins available for /skin random.")?;
                return Ok(0);
            };
            if !has_bypass_cooldown(inv) {
                engine.apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
            }
            match engine.assign_skin(
                player,
                player_name,
                chosen.display_name.clone(),
                chosen.variant,
                false,
                Some(player),
            ) {
                Ok(msg) => {
                    send_prefixed(inv, &cfg, &format!("<green>{msg}"))?;
                    Ok(1)
                }
                Err(e) => {
                    send_prefixed(inv, &cfg, &format!("<red>{e}"))?;
                    Ok(0)
                }
            }
        }
        "undo" => {
            if !has_player_perm(inv, &cfg, "skinbridge.command.undo") {
                send_prefixed(inv, &cfg, "<red>Missing permission: skinbridge.command.undo")?;
                return Ok(0);
            }
            if cfg.max_history_length == 0 {
                send_prefixed(inv, &cfg, "<red>Skin history is disabled on this server.")?;
                return Ok(0);
            }
            let uuid_str = format_abi_uuid(player);
            match engine.storage().pop_history(&uuid_str) {
                Ok(Some(prev)) => {
                    match engine.assign_skin(
                        player,
                        player_name,
                        prev.skin_identifier,
                        prev.skin_variant,
                        false,
                        Some(player),
                    ) {
                        Ok(msg) => {
                            send_prefixed(inv, &cfg, &format!("<green>Reverted: {msg}"))?;
                            Ok(1)
                        }
                        Err(e) => {
                            send_prefixed(inv, &cfg, &format!("<red>{e}"))?;
                            Ok(0)
                        }
                    }
                }
                Ok(None) => {
                    send_prefixed(inv, &cfg, "<yellow>No previous skin found in your history.")?;
                    Ok(0)
                }
                Err(e) => {
                    send_prefixed(inv, &cfg, &format!("<red>History lookup failed: {e}"))?;
                    Ok(0)
                }
            }
        }
        _ => {
            // Shorthand: `/skin <name|url> [classic|slim]`
            let variant = tokens.get(1).and_then(|v| SkinVariant::parse_opt(v));
            if is_skin_url(first) {
                if !has_player_perm(inv, &cfg, "skinbridge.command.set.url") {
                    send_prefixed(
                        inv,
                        &cfg,
                        "<red>Missing permission: skinbridge.command.set.url",
                    )?;
                    return Ok(0);
                }
                run_player_set_url(engine, inv, &cfg, player, player_name, first, variant)
            } else {
                run_player_set_name(engine, inv, &cfg, player, player_name, first, variant)
            }
        }
    }
}

fn run_player_set_url(
    engine: &Arc<SkinEngine>,
    inv: &Invocation<'_>,
    cfg: &SkinBridgeConfig,
    player: AbiUuid,
    player_name: String,
    url: &str,
    variant: Option<SkinVariant>,
) -> Result<i32> {
    if !is_skin_url(url) {
        send_prefixed(inv, cfg, "<red>Skin URL must start with http:// or https://")?;
        return Ok(0);
    }
    if !cfg.allow_mineskin_api {
        send_prefixed(inv, cfg, "<red>URL skin generation (MineSkin API) is disabled.")?;
        return Ok(0);
    }
    if !cfg.is_url_allowed(url) {
        send_prefixed(inv, cfg, "<red>That URL host is not permitted on this server.")?;
        return Ok(0);
    }
    if let Some(wait) = enforce_cooldown(engine, inv, player, cfg) {
        send_prefixed(
            inv,
            cfg,
            &format!("<red>Please wait <gold>{wait}s</gold> before changing your skin again."),
        )?;
        return Ok(0);
    }
    if !has_bypass_cooldown(inv) {
        engine.apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
    }
    match engine.assign_skin(player, player_name, url.to_owned(), variant, false, Some(player)) {
        Ok(msg) => {
            send_prefixed(inv, cfg, &format!("<green>{msg}"))?;
            Ok(1)
        }
        Err(e) => {
            send_prefixed(inv, cfg, &format!("<red>{e}"))?;
            Ok(0)
        }
    }
}

fn run_player_set_name(
    engine: &Arc<SkinEngine>,
    inv: &Invocation<'_>,
    cfg: &SkinBridgeConfig,
    player: AbiUuid,
    player_name: String,
    skin_name: &str,
    variant: Option<SkinVariant>,
) -> Result<i32> {
    if !has_player_perm(inv, cfg, "skinbridge.command.set") {
        send_prefixed(inv, cfg, "<red>Missing permission: skinbridge.command.set")?;
        return Ok(0);
    }
    let has_known = engine.find_recommended(skin_name).is_some()
        || engine.storage().find_skin_by_name(skin_name).ok().flatten().is_some();
    if !has_known && !is_valid_mc_username(skin_name) {
        send_prefixed(
            inv,
            cfg,
            &format!("<red>Invalid skin name '{skin_name}'. Use a valid Minecraft username or /skin url <url>."),
        )?;
        return Ok(0);
    }
    if cfg.is_skin_disabled(skin_name) && !check_sender_perm(inv, "skinbridge.bypassdisabled") {
        send_prefixed(inv, cfg, &format!("<red>The skin '{skin_name}' is disabled."))?;
        return Ok(0);
    }
    if cfg.per_skin_perms_active() {
        let own = skin_name.eq_ignore_ascii_case(&player_name)
            && has_player_perm(inv, cfg, "skinbridge.ownskin");
        let per_node = format!("skinbridge.skin.{}", skin_name.to_ascii_lowercase());
        let allowed = own
            || check_sender_perm(inv, &per_node)
            || check_sender_perm(inv, "skinbridge.skin.*");
        if !allowed {
            send_prefixed(
                inv,
                cfg,
                &format!("<red>You do not have permission for skin '{skin_name}' ({per_node})."),
            )?;
            return Ok(0);
        }
    }
    if let Some(wait) = enforce_cooldown(engine, inv, player, cfg) {
        send_prefixed(
            inv,
            cfg,
            &format!("<red>Please wait <gold>{wait}s</gold> before changing your skin again."),
        )?;
        return Ok(0);
    }
    if !has_bypass_cooldown(inv) {
        engine.apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
    }
    match engine.assign_skin(
        player,
        player_name,
        skin_name.to_owned(),
        variant,
        false,
        Some(player),
    ) {
        Ok(msg) => {
            send_prefixed(inv, cfg, &format!("<green>{msg}"))?;
            Ok(1)
        }
        Err(e) => {
            send_prefixed(inv, cfg, &format!("<red>{e}"))?;
            Ok(0)
        }
    }
}

fn handle_admin_command(
    engine: &Arc<SkinEngine>,
    inv: &Invocation<'_>,
    tokens: &[String],
) -> Result<i32> {
    let cfg = engine.config();
    let Some(sub) = tokens.first().map(String::as_str) else {
        send_multiline(inv, &format_admin_help(&cfg))?;
        return Ok(1);
    };

    let sub_lower = sub.to_ascii_lowercase();
    let perm_needed = match sub_lower.as_str() {
        "reload" => Some("skinbridge.admincommand.reload"),
        "status" => Some("skinbridge.admincommand.status"),
        "set" => Some("skinbridge.admincommand.set"),
        "clear" => Some("skinbridge.admincommand.clear"),
        "drop" => Some("skinbridge.admincommand.drop"),
        "purgeolddata" => Some("skinbridge.admincommand.purgeolddata"),
        "applyskin" => Some("skinbridge.admincommand.applyskin"),
        "applyskinall" => Some("skinbridge.admincommand.applyskinall"),
        "props" => Some("skinbridge.admincommand.props"),
        "import" => Some("skinbridge.admincommand.import"),
        _ => None,
    };
    if let Some(perm) = perm_needed
        && !check_sender_perm(inv, perm)
    {
        send_prefixed(inv, &cfg, &format!("<red>Missing permission: {perm}"))?;
        return Ok(0);
    }

    let output = execute_admin(engine, tokens);
    send_multiline(inv, &output)?;
    Ok(1)
}

/// Pure testable executor for `/skinbridge` admin subcommands.
pub fn execute_admin(engine: &Arc<SkinEngine>, tokens: &[String]) -> String {
    let cfg = engine.config();
    let p = cfg.prefix();
    let Some(sub) = tokens.first().map(String::as_str) else {
        return format_admin_help(&cfg);
    };

    match sub.to_ascii_lowercase().as_str() {
        "help" => format_admin_help(&cfg),
        "reload" => {
            let new_cfg = engine.reload();
            let src = new_cfg
                .source_path
                .as_ref()
                .map_or_else(|| "defaults".to_owned(), |path| path.display().to_string());
            format!(
                "{p}<green>Reloaded configuration from <gold>{src}</gold> (TTL: {}m, cooldown: {}s, defaultSkins: {}).",
                new_cfg.skin_expires_after_mins,
                new_cfg.skin_change_cooldown_secs,
                new_cfg.default_skins.enabled
            )
        }
        "status" => {
            let (stats, recs) = engine.status_counts().unwrap_or_default();
            let src = cfg
                .source_path
                .as_ref()
                .map_or_else(|| "defaults".to_owned(), |path| path.display().to_string());
            let mut lines = Vec::new();
            lines.push(format!("{p}<gold>SkinBridge v0.1.0</gold> <gray>(Native Rust for Soulshale)"));
            lines.push(format!(" <gray>Config: <white>{src}"));
            lines.push(format!(
                " <gray>Storage (SQLite WAL): <white>{} players, {} skins, {} uuid_cache, {} history, {} recommendations",
                stats.players, stats.skins, stats.uuid_cache, stats.history, recs
            ));
            lines.push(format!(
                " <gray>APIs: <white>Mojang={}, MineSkin={}, ElyBy={}, OfflineMode={}",
                !cfg.no_connections && !cfg.ely_by_enabled,
                !cfg.no_connections && cfg.allow_mineskin_api,
                cfg.ely_by_enabled,
                cfg.no_connections
            ));
            lines.push(format!(
                " <gray>TTL: <white>skins={}m, uuids={}m, disallowAutoUpdate={}",
                cfg.skin_expires_after_mins,
                cfg.uuid_expires_after_mins,
                cfg.disallow_auto_update_skin
            ));
            lines.join("\n")
        }
        "set" => {
            let (Some(target_arg), Some(skin_arg)) = (tokens.get(1), tokens.get(2)) else {
                return format!("{p}<red>Usage: /skinbridge set <player> <skin|url> [classic|slim]");
            };
            let variant = tokens.get(3).and_then(|v| SkinVariant::parse_opt(v));
            let Some((uuid, name)) = engine.resolve_target_player(target_arg) else {
                return format!("{p}<red>Player '{target_arg}' not found (must be online, UUID, or cached).");
            };
            match engine.assign_skin(uuid, name.clone(), skin_arg.clone(), variant, false, None) {
                Ok(msg) => format!("{p}<green>Target <gold>{name}</gold>: {msg}"),
                Err(e) => format!("{p}<red>Failed to set skin for {name}: {e}"),
            }
        }
        "clear" => {
            let Some(target_arg) = tokens.get(1) else {
                return format!("{p}<red>Usage: /skinbridge clear <player>");
            };
            let Some((uuid, name)) = engine.resolve_target_player(target_arg) else {
                return format!("{p}<red>Player '{target_arg}' not found.");
            };
            match engine.clear_skin(uuid) {
                Ok(true) => format!("{p}<green>Cleared skin assignment for <gold>{name}</gold>."),
                Ok(false) => format!("{p}<yellow>Player <gold>{name}</gold> had no custom skin assigned."),
                Err(e) => format!("{p}<red>Failed to clear skin for {name}: {e}"),
            }
        }
        "drop" => {
            let (Some(kind_arg), Some(name_arg)) = (tokens.get(1), tokens.get(2)) else {
                return format!("{p}<red>Usage: /skinbridge drop <player|custom|url|legacy|playerdata|all> <name>");
            };
            let lower = kind_arg.to_ascii_lowercase();
            if lower == "playerdata" {
                let Some((uuid, name)) = engine.resolve_target_player(name_arg) else {
                    return format!("{p}<red>Player '{name_arg}' not found.");
                };
                return match engine.clear_skin(uuid) {
                    Ok(true) => format!("{p}<green>Dropped player data for <gold>{name}</gold>."),
                    Ok(false) => format!("{p}<yellow>No player data found for <gold>{name}</gold>."),
                    Err(e) => format!("{p}<red>Drop failed: {e}"),
                };
            }
            let filter = if lower == "all" || lower == "skin" {
                None
            } else {
                match SkinType::parse(&lower) {
                    Some(t) => Some(t),
                    None => {
                        return format!(
                            "{p}<red>Unknown drop type '{kind_arg}'. Use: player, custom, url, legacy, playerdata, or all."
                        );
                    }
                }
            };
            match engine.storage().drop_skin(filter, name_arg) {
                Ok(n) => format!("{p}<green>Dropped <gold>{n}</gold> skin record(s) matching '{name_arg}'."),
                Err(e) => format!("{p}<red>Drop failed: {e}"),
            }
        }
        "purgeolddata" => {
            let Some(days_arg) = tokens.get(1) else {
                return format!("{p}<red>Usage: /skinbridge purgeolddata <days>");
            };
            let Ok(days) = days_arg.parse::<i64>() else {
                return format!("{p}<red>Invalid number of days: '{days_arg}'");
            };
            if days < 0 {
                return format!("{p}<red>Days must be >= 0.");
            }
            let now = now_epoch_secs();
            let cutoff = now.saturating_sub(days.saturating_mul(86_400));
            match engine.storage().purge_old_data(cutoff, now) {
                Ok((skins, uuids, cooldowns)) => format!(
                    "{p}<green>Purged data older than <gold>{days}</gold> day(s): {skins} skins, {uuids} UUIDs, {cooldowns} expired cooldowns."
                ),
                Err(e) => format!("{p}<red>Purge failed: {e}"),
            }
        }
        "applyskin" => {
            let Some(target_arg) = tokens.get(1) else {
                return format!("{p}<red>Usage: /skinbridge applyskin <player>");
            };
            let Some((uuid, name)) = engine.resolve_target_player(target_arg) else {
                return format!("{p}<red>Player '{target_arg}' not found.");
            };
            match engine.reapply_online_player(uuid) {
                Ok(true) => format!("{p}<green>Reapplied skin for <gold>{name}</gold>."),
                Ok(false) => format!("{p}<yellow>Player <gold>{name}</gold> is offline or has no skin to apply."),
                Err(e) => format!("{p}<red>Apply failed: {e}"),
            }
        }
        "applyskinall" => {
            let online = Player::online().unwrap_or_default();
            let mut applied = 0usize;
            for pl in &online {
                if matches!(engine.reapply_online_player(pl.uuid()), Ok(true)) {
                    applied += 1;
                }
            }
            format!(
                "{p}<green>Reapplied skins to <gold>{applied}/{}</gold> online player(s).",
                online.len()
            )
        }
        "props" => {
            let Some(target_arg) = tokens.get(1) else {
                return format!("{p}<red>Usage: /skinbridge props <player>");
            };
            let Some((uuid, name)) = engine.resolve_target_player(target_arg) else {
                return format!("{p}<red>Player '{target_arg}' not found.");
            };
            format_player_props(engine, uuid, &name, p)
        }
        "import" => match engine.import_skinsrestorer() {
            Ok(rep) => format!(
                "{p}<green>Imported legacy data: <gold>{}</gold> players, <gold>{}</gold> skins, <gold>{}</gold> UUID cache, <gold>{}</gold> cooldowns, <gold>{}</gold> recommendations ({} skipped).",
                rep.players_imported,
                rep.skins_imported,
                rep.uuid_cache_imported,
                rep.cooldowns_imported,
                rep.recommendations_loaded,
                rep.skipped
            ),
            Err(e) => format!("{p}<red>Import failed: {e}"),
        },
        other => format!("{p}<red>Unknown /skinbridge subcommand '{other}'. Run <gold>/skinbridge help</gold>."),
    }
}

fn format_player_props(engine: &SkinEngine, uuid: AbiUuid, name: &str, prefix: &str) -> String {
    if let Some(active) = engine.get_active_skin(uuid) {
        let dec = active.decoded.as_ref();
        let tid = dec
            .and_then(|d| d.texture_id.as_deref())
            .unwrap_or("unknown");
        let url = dec
            .and_then(|d| d.texture_url.as_deref())
            .unwrap_or("unknown");
        let model = dec.map_or("classic", |d| d.variant.as_str());
        let prof = dec
            .and_then(|d| d.profile_name.as_deref())
            .unwrap_or("unknown");
        return format!(
            "{prefix}<gold>Skin Props for {name}</gold> ({}):\n <gray>Skin: <white>{} ({})\n <gray>Profile: <white>{prof} <gray>Model: <white>{model} <gray>Signed: <white>{}\n <gray>Texture ID: <white>{tid}\n <gray>Texture URL: <white>{url}",
            format_abi_uuid(uuid),
            active.skin_name,
            active.skin_type.as_str(),
            !active.signature.is_empty()
        );
    }

    if let Ok(raw_props) = soulshale_plugin::raw::players::profile_properties(uuid)
        && let Some((val, sig)) = extract_textures_from_properties_json(&raw_props)
    {
        let dec = decode_texture_value(&val);
        let tid = dec
            .as_ref()
            .and_then(|d| d.texture_id.as_deref())
            .unwrap_or("unknown");
        let url = dec
            .as_ref()
            .and_then(|d| d.texture_url.as_deref())
            .unwrap_or("unknown");
        let model = dec.as_ref().map_or("classic", |d| d.variant.as_str());
        return format!(
            "{prefix}<gold>Live Profile Props for {name}</gold>:\n <gray>Model: <white>{model} <gray>Signed: <white>{}\n <gray>Texture ID: <white>{tid}\n <gray>Texture URL: <white>{url}",
            !sig.is_empty()
        );
    }

    format!("{prefix}<yellow>No skin properties found for <gold>{name}</gold>.")
}

fn format_skin_help(cfg: &SkinBridgeConfig) -> String {
    if cfg.custom_help_enabled && !cfg.custom_help_message.is_empty() {
        return cfg.custom_help_message.join("\n");
    }
    let p = cfg.prefix();
    [
        format!("{p}<gold>Skin Commands:"),
        " <yellow>/skin <name> <gray>- Set your skin by Minecraft username".to_owned(),
        " <yellow>/skin set <name> [classic|slim] <gray>- Set your skin".to_owned(),
        " <yellow>/skin url <url> [classic|slim] <gray>- Set your skin from a direct image URL".to_owned(),
        " <yellow>/skin clear <gray>- Reset your skin".to_owned(),
        " <yellow>/skin update <gray>- Force refresh your current skin".to_owned(),
        " <yellow>/skin search <query> <gray>- Search available/recommended skins".to_owned(),
        " <yellow>/skin random <gray>- Apply a random recommended skin".to_owned(),
        " <yellow>/skin undo <gray>- Revert to your previous skin".to_owned(),
        " <yellow>/skins [query] <gray>- Open the visual skins selection GUI".to_owned(),
        " <yellow>/skull [player|url] [amount] <gray>- Give yourself a textured player head".to_owned(),
    ]
    .join("\n")
}

fn format_admin_help(cfg: &SkinBridgeConfig) -> String {
    let p = cfg.prefix();
    [
        format!("{p}<gold>SkinBridge Admin Commands (/skinbridge):"),
        " <yellow>/skinbridge reload <gray>- Reload config.yml and recommendations".to_owned(),
        " <yellow>/skinbridge status <gray>- Show plugin, storage, and API status".to_owned(),
        " <yellow>/skinbridge set <player> <skin|url> [classic|slim] <gray>- Set a player's skin".to_owned(),
        " <yellow>/skinbridge clear <player> <gray>- Clear a player's skin".to_owned(),
        " <yellow>/skinbridge drop <type> <name> <gray>- Drop cached skin or playerdata".to_owned(),
        " <yellow>/skinbridge purgeolddata <days> <gray>- Purge cached data older than <days>".to_owned(),
        " <yellow>/skinbridge applyskin <player> <gray>- Reapply a player's skin".to_owned(),
        " <yellow>/skinbridge applyskinall <gray>- Reapply skins for all online players".to_owned(),
        " <yellow>/skinbridge props <player> <gray>- Inspect decoded skin properties".to_owned(),
        " <yellow>/skinbridge import <gray>- Import optional legacy data from ../SkinsRestorer".to_owned(),
    ]
    .join("\n")
}

fn has_player_perm(inv: &Invocation<'_>, cfg: &SkinBridgeConfig, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let _ = cfg.skin_without_perm;
            Player::new(uuid).has_permission(node).unwrap_or(false)
        }
        _ => true,
    }
}

fn check_sender_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => Player::new(uuid).has_permission(node).unwrap_or(false),
        _ => true,
    }
}

fn has_bypass_cooldown(inv: &Invocation<'_>) -> bool {
    check_sender_perm(inv, "skinbridge.bypasscooldown")
}

fn enforce_cooldown(
    engine: &SkinEngine,
    inv: &Invocation<'_>,
    player: AbiUuid,
    cfg: &SkinBridgeConfig,
) -> Option<u64> {
    if cfg.skin_change_cooldown_secs == 0 || has_bypass_cooldown(inv) {
        return None;
    }
    let rem = engine.check_cooldown(player, "skin");
    (rem > 0).then_some(rem)
}

fn send_prefixed(inv: &Invocation<'_>, cfg: &SkinBridgeConfig, msg: &str) -> Result<()> {
    inv.reply(&Text::mini(&format!("{}{msg}", cfg.prefix())))
}

fn send_multiline(inv: &Invocation<'_>, text: &str) -> Result<()> {
    for line in text.lines() {
        inv.reply(&Text::mini(line))?;
    }
    Ok(())
}

/// Splits a command line while honoring single and double quotes.
pub fn tokenize(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == '\\'
                && let Some(next) = chars.next()
            {
                cur.push(next);
            } else if c == q {
                quote = None;
            } else {
                cur.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn suggest_skull(engine: &SkinEngine, remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let mut out = Vec::new();
        if let Ok(online) = Player::online() {
            for pl in online {
                if let Ok(n) = pl.name()
                    && n.to_ascii_lowercase().starts_with(&prefix)
                    && !out.contains(&n)
                {
                    out.push(n);
                }
            }
        }
        if let Ok(names) = engine.storage().list_skin_names(25) {
            for n in names {
                if n.to_ascii_lowercase().starts_with(&prefix) && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        for rec in engine.recommendations().into_iter().take(25) {
            if rec.skin_id.to_ascii_lowercase().starts_with(&prefix) && !out.contains(&rec.skin_id) {
                out.push(rec.skin_id);
            }
        }
        return out;
    }
    if parts.len() == 1 && remaining.ends_with(' ') {
        return vec!["1".to_owned(), "16".to_owned(), "64".to_owned()];
    }
    Vec::new()
}

fn suggest_skin(engine: &SkinEngine, remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        let subs = ["set", "url", "clear", "update", "search", "random", "undo", "help"];
        let mut out: Vec<String> = subs
            .into_iter()
            .filter(|s| s.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
        if let Ok(names) = engine.storage().list_skin_names(25) {
            for n in names {
                if n.to_ascii_lowercase().starts_with(&prefix) && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        for rec in engine.recommendations().into_iter().take(25) {
            if rec.skin_id.to_ascii_lowercase().starts_with(&prefix) && !out.contains(&rec.skin_id) {
                out.push(rec.skin_id);
            }
        }
        return out;
    }
    if parts.len() == 2 && remaining.ends_with(' ') && parts[0].eq_ignore_ascii_case("url") {
        return vec!["classic".to_owned(), "slim".to_owned()];
    }
    Vec::new()
}

fn suggest_admin(engine: &SkinEngine, remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return [
            "reload",
            "status",
            "set",
            "clear",
            "drop",
            "purgeolddata",
            "applyskin",
            "applyskinall",
            "props",
            "import",
            "help",
        ]
        .into_iter()
        .filter(|s| s.starts_with(&prefix))
        .map(str::to_owned)
        .collect();
    }
    if parts[0].eq_ignore_ascii_case("drop") && (parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' '))) {
        let prefix = parts.get(1).copied().unwrap_or("").to_ascii_lowercase();
        return ["player", "custom", "url", "legacy", "playerdata", "all"]
            .into_iter()
            .filter(|s| s.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
    }
    if matches!(
        parts[0].to_ascii_lowercase().as_str(),
        "set" | "clear" | "applyskin" | "props"
    ) && (parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' ')))
    {
        let prefix = parts.get(1).copied().unwrap_or("").to_ascii_lowercase();
        let mut names = Vec::new();
        if let Ok(online) = Player::online() {
            for pl in online {
                if let Ok(n) = pl.name()
                    && n.to_ascii_lowercase().starts_with(&prefix)
                {
                    names.push(n);
                }
            }
        }
        let _ = engine;
        return names;
    }
    Vec::new()
}
