//! `/cc` (`/chatcolor`, `/chatcolors`) commands, tab completion, and permission registration.

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};
use uuid::Uuid as StdUuid;

use crate::AdminSuite;
use crate::chatcolor::color::{
    STANDARD_COLORS, STANDARD_MODIFIERS, apply_color_string, extract_modifiers,
    format_modifiers_code, parse_color_expression, parse_color_name_or_code,
    parse_modifier_name_or_code, to_text,
};
use crate::chatcolor::config::LoadedBundle;
use crate::chatcolor::gui::{RuntimeState, open_gui};
use crate::chatcolor::placeholders::{
    HostPermissionChecker, has_color_perm, has_custom_color_perm,
    has_hex_perm, has_modifier_perm, resolve_effective_color_raw,
};

/// Static core permissions registered by `chatcolor`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("adminsuite.chatcolor.use", PermissionDefault::True),
    ("adminsuite.chatcolor.gui", PermissionDefault::True),
    ("adminsuite.chatcolor.color.*", PermissionDefault::Op),
    ("adminsuite.chatcolor.hex", PermissionDefault::Op),
    ("adminsuite.chatcolor.modifier.*", PermissionDefault::Op),
    ("adminsuite.chatcolor.custom.*", PermissionDefault::Op),
    ("adminsuite.chatcolor.admin", PermissionDefault::Op),
];

/// Registers static and dynamic permission nodes.
pub fn register_permissions(
    load: &mut Load<AdminSuite, Concurrent>,
    bundle: &LoadedBundle,
) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    for &(code, _, _) in STANDARD_COLORS {
        let _ = load.permission(&format!("adminsuite.chatcolor.color.{code}"), PermissionDefault::True);
    }
    for &(code, _) in STANDARD_MODIFIERS {
        let _ = load.permission(&format!("adminsuite.chatcolor.modifier.{code}"), PermissionDefault::Op);
    }
    for name in bundle.custom_colors.keys() {
        let _ = load.permission(&format!("adminsuite.chatcolor.custom.{name}"), PermissionDefault::Op);
    }
    for group in bundle.groups.keys() {
        let _ = load.permission(&format!("adminsuite.chatcolor.group.{group}"), PermissionDefault::Op);
    }
    Ok(())
}

/// Registers metadata for all `adminsuite.chatcolor.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("adminsuite.chatcolor.use", "Sử dụng lệnh đổi màu chat", "Use chat color commands", "/cc", 1);
    reg("adminsuite.chatcolor.gui", "Mở giao diện chọn màu chat", "Open the chat color GUI", "/cc", 1);
    reg("adminsuite.chatcolor.color.*", "Dùng mọi màu chat cơ bản", "Use all standard chat colors", "/cc", 2);
    reg("adminsuite.chatcolor.hex", "Dùng màu chat hex (#RRGGBB)", "Use hex chat colors (#RRGGBB)", "/cc", 2);
    reg("adminsuite.chatcolor.modifier.*", "Dùng mọi định dạng chữ chat", "Use all chat text modifiers", "/cc", 2);
    reg("adminsuite.chatcolor.custom.*", "Dùng mọi màu chat tùy chỉnh", "Use all custom chat colors", "/cc", 2);
    reg("adminsuite.chatcolor.group.*", "Dùng màu chat theo nhóm", "Use group chat color presets", "/cc", 2);
    reg("adminsuite.chatcolor.admin", "Toàn quyền quản trị ChatColor", "Full ChatColor administrator access", "/cc", 2);
}

/// Registers `/cc`, `/chatcolor`, and `/chatcolors`.
pub fn register_commands(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    for root in ["cc", "chatcolor", "chatcolors"] {
        let cmd = Command::<AdminSuite, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state.chatcolor, inv);
                Ok(1)
            })
            .then(
                Command::<AdminSuite, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| Ok(suggest_args(&plugin.state.chatcolor, req.remaining())))
                    .executes(|plugin, _ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch(&plugin.state.chatcolor, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("chatcolor skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "adminsuite.chatcolor.admin").unwrap_or(false)
        }
        _ => true,
    }
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    match inv.sender() {
        Sender::Player(uuid) => {
            if !has_perm(inv, "adminsuite.chatcolor.use") {
                let msg = bundle.messages.with_prefix(&bundle.messages.no_permissions);
                let _ = inv.reply(&to_text(&msg));
                return;
            }
            if bundle.config.settings.command_opens_gui && has_perm(inv, "adminsuite.chatcolor.gui") {
                let main_inv = bundle.gui.config.main_inventory.clone();
                let st = Arc::clone(state);
                if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    if let Err(err) = open_gui(&st, pctx, uuid, &main_inv) {
                        let _ = Player::new(uuid)
                            .send(to_text(&format!("&cFailed to open GUI: {err}")));
                    }
                    Ok(())
                }) {
                    let _ = inv.reply(&to_text(&format!("&cFailed to open GUI: {e}")));
                }
            } else {
                let _ = inv.reply(&to_text(&format_usage(&bundle, has_perm(inv, "adminsuite.chatcolor.admin"))));
            }
        }
        _ => {
            let _ = inv.reply(&to_text(&format_status(state)));
        }
    }
}

fn dispatch(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let Some(&first) = parts.first() else {
        return format_usage(&state.bundle(), has_perm(inv, "adminsuite.chatcolor.admin"));
    };
    let sub = first.to_ascii_lowercase();
    let bundle = state.bundle();

    match sub.as_str() {
        "gui" | "menu" => cmd_gui(state, inv, &bundle, &parts[1..]),
        "custom" => cmd_custom(state, inv, &bundle, &parts[1..]),
        "clear" | "reset" | "default" => cmd_clear(state, inv, &bundle),
        "pause" => cmd_pause(state, inv, &bundle),
        "reload" => cmd_reload(state, inv, &bundle),
        "status" => {
            if !has_perm(inv, "adminsuite.chatcolor.admin") {
                return bundle.messages.with_prefix(&bundle.messages.no_permissions);
            }
            format_status(state)
        }
        "version" | "ver" => bundle.messages.with_prefix(&format!(
            "ChatColor &fv{} &7(Native Rust Soulshale 1:1 ChatColor2 replacement)",
            env!("CARGO_PKG_VERSION")
        )),
        "help" | "?" => format_usage(&bundle, has_perm(inv, "adminsuite.chatcolor.admin")),
        _ => {
            // Two args: `/chatcolor <player> <color>`
            if parts.len() >= 2 && has_perm(inv, "adminsuite.chatcolor.admin") {
                return cmd_set_other(state, inv, &bundle, parts[0], parts[1]);
            }
            // Single arg: `/chatcolor <color|modifier|hex|custom_name>`
            cmd_set_self(state, inv, &bundle, first)
        }
    }
}

fn cmd_gui(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return "&cOnly players can open the ChatColor GUI.".to_owned();
    };
    if !has_perm(inv, "adminsuite.chatcolor.gui") {
        return bundle.messages.with_prefix(&bundle.messages.no_permissions);
    }
    let inv_name = args
        .first()
        .copied()
        .unwrap_or(&bundle.gui.config.main_inventory)
        .to_owned();
    let st = Arc::clone(state);
    if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        if let Err(err) = open_gui(&st, pctx, uuid, &inv_name) {
            let _ = Player::new(uuid)
                .send(to_text(&format!("&cFailed to open GUI '{inv_name}': {err}")));
        }
        Ok(())
    }) {
        return format!("&cFailed to open GUI: {e}");
    }
    String::new()
}

fn cmd_custom(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    let Some(&name) = args.first() else {
        let mut out = bundle
            .messages
            .with_prefix(&bundle.messages.custom_colors_list);
        for (k, v) in &bundle.custom_colors {
            let line = bundle
                .messages
                .custom_color_format
                .replace("[color]", &apply_color_string("", v))
                .replace("[color-name]", &apply_color_string(k, v));
            out.push('\n');
            out.push_str(&line);
        }
        return out;
    };

    let Sender::Player(uuid) = inv.sender() else {
        return "&cOnly players can select a custom color via '/cc custom <name>'.".to_owned();
    };
    let Some((canon_name, raw_val)) = bundle.get_custom_color(name) else {
        return bundle
            .messages
            .with_prefix(&bundle.messages.invalid_custom_color);
    };
    let perms = HostPermissionChecker::new(uuid);
    if !has_custom_color_perm(&perms, canon_name) {
        return bundle
            .messages
            .with_prefix(&bundle.messages.no_custom_color_permissions);
    }
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let _ = state.store.set_color(std_uuid, format!("%{canon_name}"));
    let preview = apply_color_string(canon_name, raw_val);
    bundle.messages.with_prefix(
        &bundle
            .messages
            .set_own_color
            .replace("[color-name]", &preview),
    )
}

fn cmd_clear(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return "&cOnly players can clear their own color.".to_owned();
    };
    if !has_perm(inv, "adminsuite.chatcolor.use") {
        return bundle.messages.with_prefix(&bundle.messages.no_permissions);
    }
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let _ = state.store.clear_color(std_uuid);
    bundle.messages.with_prefix(&bundle.messages.color_cleared)
}

fn cmd_pause(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return "&cOnly players can pause their chat color.".to_owned();
    };
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let now_paused = state.toggle_pause(std_uuid);
    let msg = if now_paused {
        &bundle.messages.player_paused
    } else {
        &bundle.messages.player_unpaused
    };
    bundle.messages.with_prefix(msg)
}

fn cmd_reload(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
) -> String {
    if !has_perm(inv, "adminsuite.chatcolor.admin") {
        return bundle.messages.with_prefix(&bundle.messages.no_permissions);
    }
    match state.reload() {
        Ok(fresh) => fresh.messages.with_prefix(&format!(
            "{} &7({} custom, {} groups, {} guis, {} players)",
            fresh.messages.reloaded_messages,
            fresh.custom_colors.len(),
            fresh.groups.len(),
            fresh.gui.inventories.len(),
            state.store.player_count()
        )),
        Err(e) => format!("&cReload failed: {e}"),
    }
}

fn cmd_set_self(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    token: &str,
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return format_usage(bundle, true);
    };
    if !has_perm(inv, "adminsuite.chatcolor.use") {
        return bundle.messages.with_prefix(&bundle.messages.no_permissions);
    }

    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let perms = HostPermissionChecker::new(uuid);

    if let Some(mod_ch) = parse_modifier_name_or_code(token) {
        if !has_modifier_perm(&perms, mod_ch) {
            return bundle.messages.with_prefix(
                &bundle
                    .messages
                    .no_mod_perms
                    .replace("[modifier]", bundle.messages.modifier_name(mod_ch)),
            );
        }
        let current = state.store.get(std_uuid);
        if current.is_custom() {
            return bundle
                .messages
                .with_prefix(&bundle.messages.cannot_modify_custom_color);
        }
        let mut mods = extract_modifiers(&current.color);
        if let Some(pos) = mods.iter().position(|&m| m == mod_ch) {
            mods.remove(pos);
        } else {
            mods.push(mod_ch);
        }
        let base = parse_color_expression(&current.color)
            .map(|(spec, _)| match spec {
                crate::chatcolor::color::ColorSpec::Legacy(c) => format!("&{c}"),
                crate::chatcolor::color::ColorSpec::Hex(rgb) => rgb.to_legacy_hex(),
                _ => bundle.config.settings.default_color.clone(),
            })
            .unwrap_or_else(|| bundle.config.settings.default_color.clone());
        let new_color = format!("{base}{}", format_modifiers_code(&mods));
        let _ = state.store.set_color(std_uuid, &new_color);
        let preview = apply_color_string(&new_color, &new_color);
        return bundle.messages.with_prefix(
            &bundle
                .messages
                .set_own_color
                .replace("[color-name]", &preview),
        );
    }

    if let Some(code) = parse_color_name_or_code(token) {
        if !has_color_perm(&perms, code) {
            return bundle.messages.with_prefix(
                &bundle
                    .messages
                    .no_color_perms
                    .replace("[color]", bundle.messages.color_name(code)),
            );
        }
        let current = state.store.get(std_uuid);
        let mods = if current.is_custom() {
            Vec::new()
        } else {
            extract_modifiers(&current.color)
        };
        let new_color = format!("&{code}{}", format_modifiers_code(&mods));
        let _ = state.store.set_color(std_uuid, &new_color);
        let preview = format!("&{code}{}", bundle.messages.color_name(code));
        return bundle.messages.with_prefix(
            &bundle
                .messages
                .set_own_color
                .replace("[color-name]", &preview),
        );
    }

    if let Some((spec, mods)) = parse_color_expression(token) {
        let needs_hex_perm = matches!(
            spec,
            crate::chatcolor::color::ColorSpec::Hex(_)
                | crate::chatcolor::color::ColorSpec::Gradient(_)
                | crate::chatcolor::color::ColorSpec::Pattern(_)
        );
        if needs_hex_perm && !has_hex_perm(&perms) {
            return bundle
                .messages
                .with_prefix(&bundle.messages.no_hex_permissions);
        }
        let canonical = match spec {
            crate::chatcolor::color::ColorSpec::Hex(rgb) => {
                format!("{}{}", rgb.to_legacy_hex(), format_modifiers_code(&mods))
            }
            crate::chatcolor::color::ColorSpec::Legacy(c) => format!("&{c}{}", format_modifiers_code(&mods)),
            _ => token.to_owned(),
        };
        let _ = state.store.set_color(std_uuid, &canonical);
        let preview = apply_color_string(&canonical, &canonical);
        return bundle.messages.with_prefix(
            &bundle
                .messages
                .set_own_color
                .replace("[color-name]", &preview),
        );
    }

    if let Some((canon_name, raw_val)) = bundle.get_custom_color(token) {
        if !has_custom_color_perm(&perms, canon_name) {
            return bundle
                .messages
                .with_prefix(&bundle.messages.no_custom_color_permissions);
        }
        let _ = state.store.set_color(std_uuid, format!("%{canon_name}"));
        let preview = apply_color_string(canon_name, raw_val);
        return bundle.messages.with_prefix(
            &bundle
                .messages
                .set_own_color
                .replace("[color-name]", &preview),
        );
    }

    bundle.messages.with_prefix(
        &bundle
            .messages
            .invalid_color
            .replace("[color]", token),
    )
}

fn cmd_set_other(
    state: &Arc<RuntimeState>,
    _inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    target_name: &str,
    color_arg: &str,
) -> String {
    let Ok(target) = Player::find(target_name) else {
        return bundle
            .messages
            .with_prefix(&bundle.messages.player_not_joined);
    };
    let target_uuid = StdUuid::from_bytes(uuid_to_bytes(target.uuid()));
    let resolved_name = target.name().unwrap_or_else(|_| target_name.to_owned());

    let (stored, preview) = if color_arg.eq_ignore_ascii_case("default")
        || color_arg.eq_ignore_ascii_case("clear")
    {
        (
            bundle.config.settings.default_color.clone(),
            bundle.messages.default.clone(),
        )
    } else if let Some(code) = parse_color_name_or_code(color_arg) {
        (
            format!("&{code}"),
            format!("&{code}{}", bundle.messages.color_name(code)),
        )
    } else if let Some((canon, raw_val)) = bundle.get_custom_color(color_arg) {
        (format!("%{canon}"), apply_color_string(canon, raw_val))
    } else if parse_color_expression(color_arg).is_some() {
        (
            color_arg.to_owned(),
            apply_color_string(color_arg, color_arg),
        )
    } else {
        return bundle
            .messages
            .with_prefix(&bundle.messages.invalid_color.replace("[color]", color_arg));
    };

    let _ = state.store.set_color(target_uuid, stored);
    if bundle.config.settings.notify_others {
        let perms = HostPermissionChecker::new(target.uuid());
        let data = state.store.get(target_uuid);
        let eff = resolve_effective_color_raw(bundle, &data, &perms);
        let sample = apply_color_string(&preview, &eff);
        let notify = bundle.messages.with_prefix(
            &bundle
                .messages
                .player_set_your_color
                .replace("[player]", "Admin")
                .replace("[color-name]", &sample),
        );
        let _ = target.send(to_text(&notify));
    }

    bundle.messages.with_prefix(
        &bundle
            .messages
            .set_others_color
            .replace("[player]", &resolved_name)
            .replace("[color-name]", &preview),
    )
}

fn format_usage(bundle: &LoadedBundle, is_admin: bool) -> String {
    let mut lines = vec![
        bundle.messages.with_prefix("&eChatColor Commands:"),
        " &7- &b/cc <color|modifier> &7- Set color or toggle modifier".to_owned(),
        " &7- &b/cc custom <name> &7- Select a custom/gradient color".to_owned(),
        " &7- &b/cc gui &7- Open the interactive color picker GUI".to_owned(),
        " &7- &b/cc clear &7- Reset to default color".to_owned(),
        " &7- &b/cc pause &7- Pause/unpause your chat color".to_owned(),
        " &7- &b/cc version &7- Show plugin version".to_owned(),
    ];
    if is_admin {
        lines.push(" &7- &c/cc <player> <color> &7- Set another player's color".to_owned());
        lines.push(" &7- &c/cc reload &7- Reload all ChatColor2 YAML configs".to_owned());
        lines.push(" &7- &c/cc status &7- Show plugin status".to_owned());
    }
    lines.join("\n")
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    format!(
        "&bChatColor &fv{} &7| dir={} | custom={} | groups={} | guis={} | players={} | paused={}",
        env!("CARGO_PKG_VERSION"),
        b.config_dir.display(),
        b.custom_colors.len(),
        b.groups.len(),
        b.gui.inventories.len(),
        state.store.player_count(),
        state.paused.read().len(),
    )
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let bundle = state.bundle();
    let tokens: Vec<&str> = remaining.split_whitespace().collect();
    let trailing_space = remaining.ends_with(' ');

    if tokens.is_empty() || (tokens.len() == 1 && !trailing_space) {
        let prefix = tokens.first().copied().unwrap_or("").to_ascii_lowercase();
        let mut out: Vec<String> = [
            "gui", "custom", "clear", "pause", "reload", "status", "version", "help",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        for &(_, name, _) in STANDARD_COLORS {
            out.push(name.to_owned());
        }
        for &(_, name) in STANDARD_MODIFIERS {
            out.push(name.to_owned());
        }
        out.retain(|s| s.to_ascii_lowercase().starts_with(&prefix));
        return out;
    }

    if tokens[0].eq_ignore_ascii_case("custom") {
        let prefix = if trailing_space {
            ""
        } else {
            tokens.get(1).copied().unwrap_or("")
        }
        .to_ascii_lowercase();
        return bundle
            .custom_colors
            .keys()
            .filter(|k| k.to_ascii_lowercase().starts_with(&prefix))
            .cloned()
            .collect();
    }

    Vec::new()
}
