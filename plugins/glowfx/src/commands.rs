//! `/gfx` (`/glowfx`, `/glow`) command tree, subcommands, tab completion, and
//! `fancyglow.*` permission matrix.

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};

use crate::GlowFx;
use crate::color::{GlowColor, GlowMode, SpeedModifier};
use crate::config::render_text;
use crate::engine::{SetGlowOutcome, player_world_name};
use crate::gui;

/// Permission to open the Glow Selector GUI (`default: true`).
pub const PERM_GUI: &str = "fancyglow.gui";
/// Permission granting all 16 static glow colors (`default: op`).
pub const PERM_ALL_COLORS: &str = "fancyglow.all_colors";
/// Permission for Rainbow animated glow (`default: op`).
pub const PERM_RAINBOW: &str = "fancyglow.rainbow";
/// Permission for Flashing animated glow (`default: op`).
pub const PERM_FLASHING: &str = "fancyglow.flashing";
/// Full admin wildcard permission (`default: op`).
pub const PERM_ADMIN: &str = "fancyglow.admin";
/// Permission to set another player's glow via `/glow set` (`default: op`).
pub const PERM_SET: &str = "fancyglow.set";
/// Permission to reload `config.yml` via `/glow reload` (`default: op`).
pub const PERM_RELOAD: &str = "fancyglow.reload";
/// Permission to disable own glow (`default: true`).
pub const PERM_DISABLE_SELF: &str = "fancyglow.disable";
/// Permission to disable another player's glow (`default: op`).
pub const PERM_DISABLE_OTHERS: &str = "fancyglow.disable.others";
/// Permission to disable everyone's glow (`default: op`).
pub const PERM_DISABLE_EVERYONE: &str = "fancyglow.disable.everyone";

/// Pure permission check for a static glow color.
#[must_use]
pub fn has_color_perm(has_perm: impl Fn(&str) -> bool, color: GlowColor) -> bool {
    has_perm(PERM_ADMIN)
        || has_perm("fancyglow.*")
        || has_perm(PERM_ALL_COLORS)
        || has_perm(&color.permission_node())
}

/// Pure permission check for Rainbow mode.
#[must_use]
pub fn has_rainbow_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_RAINBOW)
}

/// Pure permission check for Flashing mode.
#[must_use]
pub fn has_flashing_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_FLASHING)
}

/// Pure permission check for opening the GUI.
#[must_use]
pub fn has_gui_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_GUI)
}

/// Pure permission check for `/glow set`.
#[must_use]
pub fn has_set_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_SET)
}

/// Pure permission check for `/glow reload`.
#[must_use]
pub fn has_reload_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_RELOAD)
}

/// Pure permission check for disabling another player's glow.
#[must_use]
pub fn has_disable_others_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN)
        || has_perm("fancyglow.*")
        || has_perm(PERM_SET)
        || has_perm(PERM_DISABLE_OTHERS)
}

/// Pure permission check for disabling everyone's glow.
#[must_use]
pub fn has_disable_everyone_perm(has_perm: impl Fn(&str) -> bool) -> bool {
    has_perm(PERM_ADMIN) || has_perm("fancyglow.*") || has_perm(PERM_DISABLE_EVERYONE)
}

/// Pure permission check for any [`GlowMode`].
#[must_use]
pub fn has_mode_perm(has_perm: impl Fn(&str) -> bool, mode: GlowMode) -> bool {
    match mode {
        GlowMode::None => true,
        GlowMode::Static(c) => has_color_perm(has_perm, c),
        GlowMode::Rainbow => has_rainbow_perm(has_perm),
        GlowMode::Flashing(c) => has_flashing_perm(&has_perm) && has_color_perm(&has_perm, c),
        GlowMode::FlashingRainbow => has_flashing_perm(&has_perm) && has_rainbow_perm(&has_perm),
    }
}

/// Registers every `fancyglow.*` permission node.
pub fn register_permissions(load: &mut Load<GlowFx, soulshale_plugin::Concurrent>) -> Result<()> {
    load.permission(PERM_GUI, PermissionDefault::True)?;
    load.permission(PERM_ALL_COLORS, PermissionDefault::Op)?;
    for color in GlowColor::ALL {
        load.permission(&color.permission_node(), PermissionDefault::Op)?;
    }
    load.permission(PERM_RAINBOW, PermissionDefault::Op)?;
    load.permission(PERM_FLASHING, PermissionDefault::Op)?;
    load.permission(PERM_ADMIN, PermissionDefault::Op)?;
    load.permission(PERM_SET, PermissionDefault::Op)?;
    load.permission(PERM_RELOAD, PermissionDefault::Op)?;
    load.permission(PERM_DISABLE_SELF, PermissionDefault::True)?;
    load.permission(PERM_DISABLE_OTHERS, PermissionDefault::Op)?;
    load.permission(PERM_DISABLE_EVERYONE, PermissionDefault::Op)?;
    Ok(())
}

/// Registers metadata for all `fancyglow.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_GUI, "Mở giao diện chọn màu phát sáng", "Open the glow color GUI", "/gfx", 1);
    reg(PERM_ALL_COLORS, "Dùng tất cả màu phát sáng", "Use all glow colors", "/gfx", 2);
    reg(PERM_RAINBOW, "Dùng hiệu ứng phát sáng cầu vồng", "Use rainbow glow mode", "/gfx", 2);
    reg(PERM_FLASHING, "Dùng hiệu ứng phát sáng nhấp nháy", "Use flashing glow mode", "/gfx", 2);
    reg(PERM_ADMIN, "Toàn quyền quản trị GlowFx", "Full GlowFx administrator access", "/gfx", 2);
    reg(PERM_SET, "Đặt màu phát sáng cho người chơi", "Set glow mode for players", "/gfx", 2);
    reg(PERM_RELOAD, "Tải lại cấu hình GlowFx", "Reload GlowFx config", "/gfx", 2);
    reg(PERM_DISABLE_SELF, "Tự tắt hiệu ứng phát sáng", "Disable your own glow effect", "/gfx", 1);
    reg(PERM_DISABLE_OTHERS, "Tắt hiệu ứng phát sáng của người khác", "Disable another player's glow", "/gfx", 2);
    reg(PERM_DISABLE_EVERYONE, "Tắt hiệu ứng phát sáng của mọi người", "Disable glow for everyone", "/gfx", 2);
}

type Cmd = Command<GlowFx, soulshale_plugin::Concurrent>;

/// Registers `/gfx`, `/glowfx`, and `/glow`.
pub fn register_commands(load: &mut Load<GlowFx, soulshale_plugin::Concurrent>) -> Result<()> {
    let mut registered = 0usize;
    for alias in ["gfx", "glowfx", "glow"] {
        match load.command(build_glow_tree(alias)) {
            Ok(()) => registered += 1,
            Err(err) => {
                soulshale_plugin::warn!("glowfx: command alias '/{alias}' skipped: {err}");
            }
        }
    }
    if registered == 0 {
        return Err(soulshale_plugin::Error::new(
            soulshale_plugin::ErrorCode::InvalidArgument,
            "glowfx failed to register any command alias",
        ));
    }
    Ok(())
}

fn build_glow_tree(alias: &str) -> Cmd {
    Cmd::literal(alias)
        .executes(handle_bare_glow)
        .then(
            Cmd::argument("args", ArgType::GreedyString)
                .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                .executes(|plugin, ctx, inv| {
                    let raw = inv.string("args").unwrap_or_default();
                    dispatch_args(plugin, ctx, inv, raw)
                }),
        )
}

/// Computes tab-completion suggestions for `/glow <args>`.
#[must_use]
pub fn suggest_args(remaining: &str) -> Vec<String> {
    let ends_space = remaining.ends_with(' ');
    let parts: Vec<&str> = remaining.split_whitespace().collect();

    let mut base_subs: Vec<&str> = vec![
        "color", "disable", "off", "set", "gui", "list", "status", "reload", "version", "help",
        "rainbow", "flashing", "none",
    ];
    for c in GlowColor::ALL {
        base_subs.push(c.canonical_name());
    }

    if parts.is_empty() || (parts.len() == 1 && !ends_space) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return base_subs
            .into_iter()
            .filter(|s| s.starts_with(&prefix))
            .map(str::to_owned)
            .collect();
    }

    let sub = parts.first().copied().unwrap_or("").to_ascii_lowercase();
    let current = if ends_space {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();

    match sub.as_str() {
        "color" => {
            let mut choices: Vec<&str> = vec!["rainbow", "flashing", "off", "none"];
            for c in GlowColor::ALL {
                choices.push(c.canonical_name());
            }
            choices
                .into_iter()
                .filter(|s| s.starts_with(&current))
                .map(str::to_owned)
                .collect()
        }
        "rainbow" => ["normal", "slow", "fast"]
            .into_iter()
            .filter(|s| s.starts_with(&current))
            .map(str::to_owned)
            .collect(),
        "set" => {
            let arg_idx = if ends_space {
                parts.len()
            } else {
                parts.len().saturating_sub(1)
            };
            if arg_idx == 1 {
                online_player_names(&current)
            } else if arg_idx == 2 {
                let mut choices: Vec<&str> = vec!["rainbow", "flashing", "off", "none"];
                for c in GlowColor::ALL {
                    choices.push(c.canonical_name());
                }
                choices
                    .into_iter()
                    .filter(|s| s.starts_with(&current))
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            }
        }
        "disable" | "off" => {
            let mut choices = online_player_names(&current);
            if "all".starts_with(&current) {
                choices.push("all".to_owned());
            }
            choices
        }
        "status" => online_player_names(&current),
        _ => Vec::new(),
    }
}

fn online_player_names(prefix_lower: &str) -> Vec<String> {
    Player::online()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.name().ok())
        .filter(|n| n.to_ascii_lowercase().starts_with(prefix_lower))
        .collect()
}

fn sender_perm_fn(inv: &Invocation<'_>) -> Box<dyn Fn(&str) -> bool> {
    match inv.sender() {
        Sender::Console | Sender::CommandBlock(_, _) => Box::new(|_| true),
        Sender::Player(uuid) => Box::new(move |node| {
            Player::new(uuid).has_permission(node).unwrap_or(false)
        }),
        _ => Box::new(|_| false),
    }
}

fn handle_bare_glow(plugin: &GlowFx, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let Sender::Player(player) = inv.sender() else {
        inv.reply(&render_text(&cfg.command_usage.header))?;
        inv.reply(&Text::mini(&plugin.engine.i18n.raw("cmd.bare.console_subcommands")))?;
        return Ok(1);
    };
    let perm = sender_perm_fn(inv);
    if !has_gui_perm(&*perm) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }
    if !cfg.open_glow_menu {
        return handle_status(plugin, inv, None);
    }
    let engine = Arc::clone(&plugin.engine);
    let tracker = Arc::clone(&plugin.gui_tracker);
    scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
        if let Err(err) = gui::open_glow_gui(&engine, &tracker, pctx, player) {
            let msg = engine
                .i18n
                .get("errors.gui_open_failed", &[("error", &err.to_string())]);
            let _ = Player::new(player).send(Text::mini(&msg));
        }
        Ok(())
    })?;
    Ok(1)
}

fn dispatch_args(plugin: &GlowFx, ctx: &Ctx<'_>, inv: &Invocation<'_>, raw: &str) -> Result<i32> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    let Some(&first_raw) = tokens.first() else {
        return handle_bare_glow(plugin, ctx, inv);
    };
    let first = first_raw.to_ascii_lowercase();
    let rest = &tokens[1..];

    match first.as_str() {
        "color" => handle_color_sub(plugin, ctx, inv, rest),
        "disable" | "off" => handle_disable_sub(plugin, ctx, inv, rest),
        "set" => handle_set_sub(plugin, ctx, inv, rest),
        "gui" | "menu" => handle_gui_sub(plugin, ctx, inv),
        "list" | "colors" => handle_list_sub(plugin, inv),
        "status" | "info" => handle_status(plugin, inv, rest.first().copied()),
        "reload" => handle_reload_sub(plugin, inv),
        "version" | "ver" => handle_version_sub(plugin, inv),
        "help" | "?" => handle_help_sub(plugin, inv),
        _ => {
            // Shorthand `/glow <color|rainbow|flashing|none|off> [speed]`
            // Required for FancyGlow shorthand and DeluxeMenus (`glow red`, `glow darkred`,
            // `glow purple`, `glow pink`, `glow rainbow slow`, `glow flashing`).
            if GlowMode::parse_spec(raw).is_some() {
                handle_color_sub(plugin, ctx, inv, &tokens)
            } else {
                let cfg = plugin.engine.config();
                let msg = cfg
                    .messages
                    .invalid_sub_command
                    .replace("%sub_command%", first_raw);
                inv.reply(&render_text(&msg))?;
                Ok(0)
            }
        }
    }
}

fn handle_color_sub(
    plugin: &GlowFx,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &[&str],
) -> Result<i32> {
    let cfg = plugin.engine.config();
    let Sender::Player(player) = inv.sender() else {
        inv.reply(&render_text(&cfg.messages.color_set_command_usage))?;
        return Ok(0);
    };
    if args.is_empty() {
        inv.reply(&render_text(&cfg.messages.color_command_usage))?;
        return Ok(0);
    }

    let joined = args.join(" ");
    let Some((parsed_mode, speed)) = GlowMode::parse_spec(&joined) else {
        inv.reply(&render_text(&cfg.messages.not_valid_color))?;
        return Ok(0);
    };

    let perm = sender_perm_fn(inv);
    let player_name = Player::new(player).name().unwrap_or_default();
    let world_name = player_world_name(player);

    // Special toggle semantics for `/glow flashing` and `/glow rainbow` matching FancyGlow.
    let first_lower = args.first().copied().unwrap_or("").to_ascii_lowercase();
    if first_lower == "flashing" || first_lower == "flash" || first_lower == "blink" {
        if !has_flashing_perm(&*perm) {
            inv.reply(&render_text(&cfg.messages.no_permission))?;
            return Ok(0);
        }
        // If an explicit color was supplied (`flashing red`), set directly; otherwise toggle.
        if let Some(arg2) = args.get(1)
            && let Some(c) = GlowColor::parse(arg2)
        {
            if !has_color_perm(&*perm, c) {
                inv.reply(&render_text(&cfg.messages.no_permission))?;
                return Ok(0);
            }
            return apply_and_report_self(
                plugin,
                ctx,
                inv,
                player,
                &player_name,
                &world_name,
                GlowMode::Flashing(c),
                speed,
            );
        }
        let outcome = plugin
            .engine
            .toggle_flashing_in_memory(player, &player_name, &world_name, speed);
        return report_toggle_outcome(plugin, ctx, inv, player, outcome, true);
    }

    if first_lower == "rainbow" {
        if !has_rainbow_perm(&*perm) {
            inv.reply(&render_text(&cfg.messages.no_permission))?;
            return Ok(0);
        }
        // If explicit speed arg provided (e.g. `glow rainbow slow` from DeluxeMenus), set directly.
        if args.len() > 1 {
            return apply_and_report_self(
                plugin,
                ctx,
                inv,
                player,
                &player_name,
                &world_name,
                GlowMode::Rainbow,
                speed,
            );
        }
        let outcome = plugin
            .engine
            .toggle_rainbow_in_memory(player, &player_name, &world_name, speed);
        return report_toggle_outcome(plugin, ctx, inv, player, outcome, false);
    }

    if !has_mode_perm(&*perm, parsed_mode) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }

    apply_and_report_self(
        plugin,
        ctx,
        inv,
        player,
        &player_name,
        &world_name,
        parsed_mode,
        speed,
    )
}

#[allow(clippy::too_many_arguments)]
fn apply_and_report_self(
    plugin: &GlowFx,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    player: Uuid,
    player_name: &str,
    world_name: &str,
    mode: GlowMode,
    speed: SpeedModifier,
) -> Result<i32> {
    let cfg = plugin.engine.config();
    let outcome = plugin.engine.set_player_glow(
        Some(ctx),
        player,
        player_name,
        world_name,
        mode,
        speed,
        false,
    );
    match outcome {
        SetGlowOutcome::Updated(m) => {
            let msg = match m {
                GlowMode::Rainbow | GlowMode::FlashingRainbow => &cfg.messages.enable_rainbow,
                GlowMode::Flashing(_) => &cfg.messages.enable_flashing,
                _ => &cfg.messages.enable_glow,
            };
            inv.reply(&render_text(msg))?;
            Ok(1)
        }
        SetGlowOutcome::Disabled => {
            inv.reply(&render_text(&cfg.messages.disable_glow))?;
            Ok(1)
        }
        SetGlowOutcome::AlreadySelected => {
            inv.reply(&render_text(&cfg.messages.color_already_selected))?;
            Ok(0)
        }
        SetGlowOutcome::NotGlowing => {
            inv.reply(&render_text(&cfg.messages.not_glowing))?;
            Ok(0)
        }
        SetGlowOutcome::FlashRainbowDisallowed => {
            inv.reply(&render_text(&cfg.messages.flashing_with_rainbow))?;
            Ok(0)
        }
        SetGlowOutcome::WorldDisabled => {
            inv.reply(&render_text(&cfg.messages.disabled_world_message))?;
            Ok(0)
        }
    }
}

fn report_toggle_outcome(
    plugin: &GlowFx,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    player: Uuid,
    outcome: SetGlowOutcome,
    is_flashing_toggle: bool,
) -> Result<i32> {
    let cfg = plugin.engine.config();
    match outcome {
        SetGlowOutcome::Updated(mode) => {
            plugin.engine.sync_player_visual(Some(ctx), player);
            let msg = if is_flashing_toggle {
                if mode.is_flashing() {
                    &cfg.messages.enable_flashing
                } else {
                    &cfg.messages.disable_flashing
                }
            } else if mode.is_rainbow() {
                &cfg.messages.enable_rainbow
            } else {
                &cfg.messages.disable_rainbow
            };
            inv.reply(&render_text(msg))?;
            Ok(1)
        }
        SetGlowOutcome::Disabled => {
            plugin.engine.sync_player_visual(Some(ctx), player);
            let msg = if is_flashing_toggle {
                &cfg.messages.disable_flashing
            } else {
                &cfg.messages.disable_rainbow
            };
            inv.reply(&render_text(msg))?;
            Ok(1)
        }
        SetGlowOutcome::FlashRainbowDisallowed => {
            inv.reply(&render_text(&cfg.messages.flashing_with_rainbow))?;
            Ok(0)
        }
        SetGlowOutcome::WorldDisabled => {
            inv.reply(&render_text(&cfg.messages.disabled_world_message))?;
            Ok(0)
        }
        SetGlowOutcome::AlreadySelected => {
            inv.reply(&render_text(&cfg.messages.color_already_selected))?;
            Ok(0)
        }
        SetGlowOutcome::NotGlowing => {
            inv.reply(&render_text(&cfg.messages.not_glowing))?;
            Ok(0)
        }
    }
}

fn handle_disable_sub(
    plugin: &GlowFx,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &[&str],
) -> Result<i32> {
    let cfg = plugin.engine.config();
    let perm = sender_perm_fn(inv);

    if args.is_empty() {
        let Sender::Player(player) = inv.sender() else {
            inv.reply(&render_text(&cfg.messages.disable_usage))?;
            return Ok(0);
        };
        let name = Player::new(player).name().unwrap_or_default();
        let world = player_world_name(player);
        return match plugin.engine.set_player_glow(
            Some(ctx),
            player,
            &name,
            &world,
            GlowMode::None,
            SpeedModifier::Normal,
            true,
        ) {
            SetGlowOutcome::Disabled => {
                inv.reply(&render_text(&cfg.messages.disable_glow))?;
                Ok(1)
            }
            _ => {
                inv.reply(&render_text(&cfg.messages.not_glowing))?;
                Ok(0)
            }
        };
    }

    let target_arg = args[0];
    if target_arg.eq_ignore_ascii_case("all") || target_arg == "*" {
        if !has_disable_everyone_perm(&*perm) {
            inv.reply(&render_text(&cfg.messages.no_permission))?;
            return Ok(0);
        }
        let disabled = plugin.engine.disable_all(Some(ctx));
        inv.reply(&render_text(&cfg.messages.disable_glow_everyone))?;
        return Ok(i32::try_from(disabled).unwrap_or(1));
    }

    if !has_disable_others_perm(&*perm) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }

    let Ok(target) = Player::find(target_arg) else {
        let msg = cfg
            .messages
            .unknown_target
            .replace("%player_name%", target_arg);
        inv.reply(&render_text(&msg))?;
        return Ok(0);
    };
    let target_uuid = target.uuid();
    let target_name = target.name().unwrap_or_else(|_| target_arg.to_owned());
    let target_world = player_world_name(target_uuid);

    match plugin.engine.set_player_glow(
        None,
        target_uuid,
        &target_name,
        &target_world,
        GlowMode::None,
        SpeedModifier::Normal,
        true,
    ) {
        SetGlowOutcome::Disabled => {
            let msg = cfg
                .messages
                .disable_glow_others
                .replace("%player_name%", &target_name);
            inv.reply(&render_text(&msg))?;
            Ok(1)
        }
        _ => {
            inv.reply(&render_text(&cfg.messages.target_not_glowing))?;
            Ok(0)
        }
    }
}

fn handle_set_sub(
    plugin: &GlowFx,
    _ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    args: &[&str],
) -> Result<i32> {
    let cfg = plugin.engine.config();
    let perm = sender_perm_fn(inv);
    if !has_set_perm(&*perm) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }
    if args.len() < 2 {
        inv.reply(&render_text(&cfg.messages.color_set_command_usage))?;
        return Ok(0);
    }
    let target_arg = args[0];
    let mode_spec = args[1..].join(" ");
    let Some((mode, speed)) = GlowMode::parse_spec(&mode_spec) else {
        inv.reply(&render_text(&cfg.messages.not_valid_color))?;
        return Ok(0);
    };
    let Ok(target) = Player::find(target_arg) else {
        let msg = cfg
            .messages
            .unknown_target
            .replace("%player_name%", target_arg);
        inv.reply(&render_text(&msg))?;
        return Ok(0);
    };
    let target_uuid = target.uuid();
    let target_name = target.name().unwrap_or_else(|_| target_arg.to_owned());
    let target_world = player_world_name(target_uuid);

    match plugin.engine.set_player_glow(
        None,
        target_uuid,
        &target_name,
        &target_world,
        mode,
        speed,
        true,
    ) {
        SetGlowOutcome::Updated(m) => {
            let mode_s = m.to_spec_string();
            let msg = plugin.engine.i18n.get(
                "cmd.set.updated",
                &[("player", &target_name), ("mode", &mode_s)],
            );
            inv.reply(&Text::mini(&msg))?;
            Ok(1)
        }
        SetGlowOutcome::Disabled => {
            let msg = cfg
                .messages
                .disable_glow_others
                .replace("%player_name%", &target_name);
            inv.reply(&render_text(&msg))?;
            Ok(1)
        }
        SetGlowOutcome::AlreadySelected => {
            inv.reply(&render_text(&cfg.messages.color_already_selected))?;
            Ok(0)
        }
        SetGlowOutcome::NotGlowing => {
            inv.reply(&render_text(&cfg.messages.target_not_glowing))?;
            Ok(0)
        }
        SetGlowOutcome::FlashRainbowDisallowed => {
            inv.reply(&render_text(&cfg.messages.flashing_with_rainbow))?;
            Ok(0)
        }
        SetGlowOutcome::WorldDisabled => {
            inv.reply(&render_text(&cfg.messages.disabled_world_message))?;
            Ok(0)
        }
    }
}

fn handle_gui_sub(plugin: &GlowFx, _ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let Sender::Player(player) = inv.sender() else {
        inv.reply(&Text::mini(&plugin.engine.i18n.raw("errors.gui_players_only")))?;
        return Ok(0);
    };
    let perm = sender_perm_fn(inv);
    if !has_gui_perm(&*perm) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }
    let engine = Arc::clone(&plugin.engine);
    let tracker = Arc::clone(&plugin.gui_tracker);
    scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
        if let Err(err) = gui::open_glow_gui(&engine, &tracker, pctx, player) {
            let msg = engine
                .i18n
                .get("errors.gui_open_failed", &[("error", &err.to_string())]);
            let _ = Player::new(player).send(Text::mini(&msg));
        }
        Ok(())
    })?;
    Ok(1)
}

fn handle_list_sub(plugin: &GlowFx, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let perm = sender_perm_fn(inv);
    let mut parts = Vec::with_capacity(GlowColor::ALL.len());
    for c in GlowColor::ALL {
        let marker = if has_color_perm(&*perm, c) {
            "<green>✔</green>"
        } else {
            "<red>✖</red>"
        };
        parts.push(format!("{marker} {}", cfg.color_display_mini(c)));
    }
    let joined = parts.join("<gray>, </gray>");
    inv.reply(&Text::mini(&plugin.engine.i18n.get(
        "cmd.list.colors_header",
        &[("colors", &joined)],
    )))?;
    let rb = if has_rainbow_perm(&*perm) {
        "<green>✔</green>"
    } else {
        "<red>✖</red>"
    };
    let fl = if has_flashing_perm(&*perm) {
        "<green>✔</green>"
    } else {
        "<red>✖</red>"
    };
    inv.reply(&Text::mini(&plugin.engine.i18n.get(
        "cmd.list.modes_header",
        &[("rainbow", rb), ("flashing", fl)],
    )))?;
    Ok(1)
}

fn handle_status(
    plugin: &GlowFx,
    inv: &Invocation<'_>,
    target_opt: Option<&str>,
) -> Result<i32> {
    let cfg = plugin.engine.config();
    let (target_uuid, target_name) = if let Some(name) = target_opt {
        let Ok(p) = Player::find(name) else {
            let msg = cfg.messages.unknown_target.replace("%player_name%", name);
            inv.reply(&render_text(&msg))?;
            return Ok(0);
        };
        let resolved = p.name().unwrap_or_else(|_| name.to_owned());
        (p.uuid(), resolved)
    } else {
        let Sender::Player(u) = inv.sender() else {
            let count_s = plugin.engine.active_count().to_string();
            inv.reply(&Text::mini(&plugin.engine.i18n.get(
                "cmd.status.console_count",
                &[("count", &count_s)],
            )))?;
            return Ok(1);
        };
        let self_fb = plugin.engine.i18n.raw("cmd.status.self_name");
        let resolved = Player::new(u).name().unwrap_or(self_fb);
        (u, resolved)
    };

    let state = plugin.engine.get_state(target_uuid);
    let mode = state.as_ref().map_or(GlowMode::None, |s| s.mode);
    let suppressed = state.as_ref().is_some_and(|s| s.suppressed_by_world);
    let status_text = if mode.is_active() && !suppressed {
        &cfg.messages.glow_status_true
    } else {
        &cfg.messages.glow_status_false
    };
    let mode_s = mode.to_spec_string();
    let sup_s = if suppressed {
        plugin.engine.i18n.raw("cmd.status.suppressed")
    } else {
        String::new()
    };
    inv.reply(&Text::mini(&plugin.engine.i18n.get(
        "cmd.status.line",
        &[
            ("player", &target_name),
            ("status", status_text),
            ("mode", &mode_s),
            ("suppressed", &sup_s),
        ],
    )))?;
    Ok(1)
}

fn handle_reload_sub(plugin: &GlowFx, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    let perm = sender_perm_fn(inv);
    if !has_reload_perm(&*perm) {
        inv.reply(&render_text(&cfg.messages.no_permission))?;
        return Ok(0);
    }
    let loaded = plugin.engine.reload();
    for warn in &loaded.warnings {
        soulshale_plugin::warn!("glowfx reload: {warn}");
    }
    inv.reply(&render_text(&loaded.config.messages.reload_message))?;
    Ok(1)
}

fn handle_version_sub(plugin: &GlowFx, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    inv.reply(&Text::mini(&plugin.engine.i18n.get(
        "cmd.version.line1",
        &[("version", env!("CARGO_PKG_VERSION"))],
    )))?;
    let active_s = plugin.engine.active_count().to_string();
    let persist_s = cfg.persistent_mode.to_string();
    let rb_s = cfg.rainbow_update_interval.to_string();
    let fl_s = cfg.flashing_update_interval.to_string();
    let cfg_s = plugin.engine.config_dir().display().to_string();
    inv.reply(&Text::mini(&plugin.engine.i18n.get(
        "cmd.version.line2",
        &[
            ("active", &active_s),
            ("persistent", &persist_s),
            ("rainbow", &rb_s),
            ("flashing", &fl_s),
            ("config", &cfg_s),
        ],
    )))?;
    Ok(1)
}

fn handle_help_sub(plugin: &GlowFx, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.engine.config();
    inv.reply(&render_text(&cfg.command_usage.header))?;
    let body = plugin.engine.i18n.raw("cmd.help.body");
    inv.reply(&Text::mini(&body))?;
    Ok(1)
}
