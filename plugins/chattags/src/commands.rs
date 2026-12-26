//! `/ct` (`/chattags`, `/tags`, `/tag`) command tree,
//! subcommands, tab completion, and permission registration.

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};
use uuid::Uuid as StdUuid;

use crate::ChatTags;
use crate::config::LoadedBundle;
use crate::economy::{self, PurchaseOutcome};
use crate::gui::{
    RuntimeState, TagFilter, TagSort, execute_tag_commands, open_colors_gui, open_tags_gui,
    world_folder_name,
};
use crate::placeholders::{
    HostPermissionChecker, player_has_color, player_has_tag, render_active_tag,
};
use crate::text::{
    CustomTagValidation, apply_tag_color, format_price, to_text, validate_custom_tag,
};

/// Core static permission nodes registered by `chattags`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("alonsotags.use", PermissionDefault::True),
    ("alonsotags.admin", PermissionDefault::Op),
    ("alonsotags.reload", PermissionDefault::Op),
    ("alonsotags.colors", PermissionDefault::True),
    ("alonsotags.set.others", PermissionDefault::Op),
    ("alonsotags.custom-tag", PermissionDefault::Op),
    ("alonsotags.forced-mode.bypass", PermissionDefault::Op),
];

/// Primary and alias command labels registered by `chattags`.
pub const ROOT_COMMANDS: &[&str] = &["ct", "chattags", "tags", "tag"];

/// Registers static core permissions plus all per-tag and per-color permissions from configs.
pub fn register_permissions(
    load: &mut Load<ChatTags, Concurrent>,
    bundle: &LoadedBundle,
) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    for node in bundle.all_dynamic_permissions() {
        if CORE_PERMISSIONS
            .iter()
            .any(|(core, _)| core.eq_ignore_ascii_case(&node))
        {
            continue;
        }
        let _ = load.permission(&node, PermissionDefault::Op);
    }
    Ok(())
}

/// Registers metadata for all `alonsotags.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("alonsotags.use", "Mở GUI và chọn danh hiệu chat", "Open GUI and select chat tags", "/ct", 1);
    reg("alonsotags.admin", "Toàn quyền quản trị ChatTags", "Full ChatTags administrator access", "/ct", 2);
    reg("alonsotags.reload", "Tải lại cấu hình ChatTags", "Reload ChatTags config", "/ct", 2);
    reg("alonsotags.colors", "Sử dụng màu sắc cho danh hiệu", "Use colors on chat tags", "/ct", 1);
    reg("alonsotags.set.others", "Đổi danh hiệu cho người chơi khác", "Set chat tags for other players", "/ct", 2);
    reg("alonsotags.custom-tag", "Tạo danh hiệu tùy chỉnh", "Create a custom chat tag", "/ct", 2);
    reg("alonsotags.forced-mode.bypass", "Bỏ qua chế độ bắt buộc dùng danh hiệu", "Bypass forced chat tag mode", "/ct", 2);
}

/// Registers `/ct`, `/chattags`, `/tags`, and `/tag`.
pub fn register_commands(load: &mut Load<ChatTags, Concurrent>) -> Result<()> {
    for &root in ROOT_COMMANDS {
        let cmd = Command::<ChatTags, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_bare(&plugin.state, inv);
                Ok(1)
            })
            .then(
                Command::<ChatTags, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        Ok(suggest_args(&plugin.state, req.remaining()))
                    })
                    .executes(|plugin, ctx, inv| {
                        let raw_args = inv.string("args").unwrap_or("");
                        let reply = dispatch_command(&plugin.state, ctx, inv, raw_args);
                        if !reply.is_empty() {
                            let _ = inv.reply(&to_text(&reply));
                        }
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("chattags skipped command '/{root}': {e}");
        }
    }
    Ok(())
}

fn handle_bare(state: &Arc<RuntimeState>, inv: &Invocation<'_>) {
    let bundle = state.bundle();
    match inv.sender() {
        Sender::Player(uuid) => {
            if !can_open_tags_menu(&bundle, inv) {
                let _ = inv.reply(&to_text(&bundle.config.messages.tags_menu_no_permission));
                return;
            }
            if !check_world_allowed(&bundle, uuid) {
                let _ = inv.reply(&to_text(&bundle.config.messages.disabled_world));
                return;
            }
            let st = Arc::clone(state);
            if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                if let Err(err) = open_tags_gui(
                    &st,
                    pctx,
                    uuid,
                    uuid,
                    0,
                    None,
                    TagSort::ConfigOrder,
                    None,
                ) {
                    let err_s = err.to_string();
                    let _ = Player::new(uuid).send(to_text(
                        &st.i18n.get("errors.open_tags_failed", &[("err", &err_s)]),
                    ));
                }
                Ok(())
            }) {
                let err_s = e.to_string();
                let _ = inv.reply(&to_text(
                    &state.i18n.get("errors.open_tags_failed", &[("err", &err_s)]),
                ));
            }
        }
        _ => {
            let _ = inv.reply(&to_text(&format_status(state)));
        }
    }
}

fn can_open_tags_menu(bundle: &LoadedBundle, inv: &Invocation<'_>) -> bool {
    if !has_perm(inv, "alonsotags.use") {
        return false;
    }
    let menu_perm = bundle.config.permissions.tags_menu.trim();
    if menu_perm.is_empty() || menu_perm.eq_ignore_ascii_case("none") {
        return true;
    }
    has_perm(inv, menu_perm)
}

fn check_world_allowed(bundle: &LoadedBundle, player: Uuid) -> bool {
    if bundle.config.allowed_worlds.is_empty() {
        return true;
    }
    if raw::commands::has_permission(player, &bundle.config.permissions.admin).unwrap_or(false) {
        return true;
    }
    let world_name = Player::new(player)
        .info()
        .ok()
        .and_then(|info| world_folder_name(info.world))
        .unwrap_or_default();
    bundle.is_world_allowed(&world_name)
}

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "alonsotags.admin").unwrap_or(false)
        }
        _ => true,
    }
}

fn dispatch_command(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> String {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let sub = parts.first().copied().unwrap_or("help").to_ascii_lowercase();
    let bundle = state.bundle();

    match sub.as_str() {
        "open" => cmd_open(state, inv, &bundle, &parts[1..]),
        "list" => cmd_list(state, inv, &bundle, &parts[1..]),
        "search" => cmd_search(state, inv, &bundle, &parts[1..]),
        "set" => cmd_set(state, inv, &bundle, &parts[1..]),
        "remove" | "clear" => cmd_clear(state, inv, &bundle, &parts[1..]),
        "color" | "colors" => cmd_color(state, inv, &bundle, &parts[1..]),
        "buy" | "purchase" => cmd_buy(state, ctx, inv, &bundle, &parts[1..]),
        "give" | "grant" => cmd_give(state, inv, &bundle, &parts[1..]),
        "customtag" | "setcustomtag" => cmd_custom_tag(state, inv, &bundle, &sub, &parts[1..]),
        "info" => cmd_info(state, inv, &bundle, &parts[1..]),
        "reload" => cmd_reload(state, inv, &bundle),
        "status" => {
            if !has_perm(inv, "alonsotags.admin") {
                return bundle.config.messages.no_permission.clone();
            }
            format_status(state)
        }
        "version" | "ver" => state
            .i18n
            .get("cmd.version", &[("version", env!("CARGO_PKG_VERSION"))]),
        "help" | "?" => format_help(state, &bundle, has_perm(inv, "alonsotags.admin")),
        other => {
            // Convenience: if user typed `/tags <existing_tag_id>`, attempt to equip it.
            if bundle.get_tag(other).is_some() {
                cmd_set(state, inv, &bundle, &[other])
            } else {
                format_help(state, &bundle, has_perm(inv, "alonsotags.admin"))
            }
        }
    }
}

fn cmd_open(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if let Some(&target_name) = args.first() {
        if !has_perm(inv, "alonsotags.admin") {
            return bundle.config.messages.no_permission.clone();
        }
        let Ok(target) = Player::find(target_name) else {
            return bundle.config.messages.invalid_player.clone();
        };
        let viewer = match inv.sender() {
            Sender::Player(u) => u,
            _ => target.uuid(),
        };
        let target_uuid = target.uuid();
        let st = Arc::clone(state);
        if let Err(e) = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
            if let Err(err) = open_tags_gui(
                &st,
                pctx,
                viewer,
                target_uuid,
                0,
                None,
                TagSort::ConfigOrder,
                None,
            ) {
                let err_s = err.to_string();
                let _ = Player::new(viewer).send(to_text(
                    &st.i18n.get("errors.open_tags_gui_failed", &[("err", &err_s)]),
                ));
            }
            Ok(())
        }) {
            let err_s = e.to_string();
            return state
                .i18n
                .get("errors.open_tags_gui_failed", &[("err", &err_s)]);
        }
        return String::new();
    }

    let Sender::Player(uuid) = inv.sender() else {
        return state.i18n.raw("cmd.open_console_usage");
    };
    if !can_open_tags_menu(bundle, inv) {
        return bundle.config.messages.tags_menu_no_permission.clone();
    }
    if !check_world_allowed(bundle, uuid) {
        return bundle.config.messages.disabled_world.clone();
    }
    let st = Arc::clone(state);
    if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        if let Err(err) = open_tags_gui(
            &st,
            pctx,
            uuid,
            uuid,
            0,
            None,
            TagSort::ConfigOrder,
            None,
        ) {
            let err_s = err.to_string();
            let _ = Player::new(uuid).send(to_text(
                &st.i18n.get("errors.open_tags_gui_failed", &[("err", &err_s)]),
            ));
        }
        Ok(())
    }) {
        let err_s = e.to_string();
        return state
            .i18n
            .get("errors.open_tags_gui_failed", &[("err", &err_s)]);
    }
    String::new()
}

fn cmd_list(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if !has_perm(inv, "alonsotags.use") {
        return bundle.config.messages.no_permission.clone();
    }
    let page = args
        .first()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1);
    let per_page = 10usize;
    let total = bundle.tags.len();
    let total_pages = total.div_ceil(per_page).max(1);
    let clamped = page.min(total_pages - 1);
    let start = clamped * per_page;
    let end = (start + per_page).min(total);

    let player_ctx = match inv.sender() {
        Sender::Player(u) => {
            let std_u = StdUuid::from_bytes(uuid_to_bytes(u));
            Some((state.storage.get_cached(std_u), HostPermissionChecker::new(u)))
        }
        _ => None,
    };

    let page_s = (clamped + 1).to_string();
    let total_pages_s = total_pages.to_string();
    let total_s = total.to_string();
    let mut out = state.i18n.get(
        "cmd.list_header",
        &[
            ("page", &page_s),
            ("total_pages", &total_pages_s),
            ("total", &total_s),
        ],
    );
    for tag in &bundle.tags[start..end] {
        let preview = apply_tag_color(&tag.tag, &tag.default_color);
        let badge = match &player_ctx {
            Some((data, perms)) => {
                if data.selected_tag.eq_ignore_ascii_case(&tag.id) {
                    state.i18n.raw("cmd.badge_active")
                } else if player_has_tag(tag, data, perms) {
                    state.i18n.raw("cmd.badge_unlocked")
                } else if tag.is_purchasable() {
                    state.i18n.raw("cmd.badge_buy")
                } else {
                    state.i18n.raw("cmd.badge_locked")
                }
            }
            None => {
                if tag.is_purchasable() {
                    state.i18n.raw("cmd.badge_buy")
                } else if tag.is_free_for_all() {
                    state.i18n.raw("cmd.badge_free")
                } else {
                    state.i18n.raw("cmd.badge_perm")
                }
            }
        };
        let price_part = if tag.is_purchasable() {
            format!(" &7(${})", format_price(tag.price))
        } else {
            String::new()
        };
        out.push_str(&format!("\n&8- {badge} &f{} &7-> {preview}{price_part}", tag.id));
    }
    out
}

fn cmd_search(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if args.is_empty() {
        return state.i18n.raw("cmd.search_usage");
    }
    let query = args.join(" ");
    if let Sender::Player(uuid) = inv.sender() {
        if !can_open_tags_menu(bundle, inv) {
            return bundle.config.messages.tags_menu_no_permission.clone();
        }
        let st = Arc::clone(state);
        if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            if let Err(err) = open_tags_gui(
                &st,
                pctx,
                uuid,
                uuid,
                0,
                Some(TagFilter::All),
                TagSort::ConfigOrder,
                Some(query),
            ) {
                let err_s = err.to_string();
                let _ = Player::new(uuid).send(to_text(
                    &st.i18n.get("errors.open_search_gui_failed", &[("err", &err_s)]),
                ));
            }
            Ok(())
        }) {
            let err_s = e.to_string();
            return state
                .i18n
                .get("errors.open_search_gui_failed", &[("err", &err_s)]);
        }
        return String::new();
    }
    let q_low = query.to_ascii_lowercase();
    let matches: Vec<&str> = bundle
        .tags
        .iter()
        .filter(|t| {
            t.id.to_ascii_lowercase().contains(&q_low)
                || t.displayname.to_ascii_lowercase().contains(&q_low)
        })
        .map(|t| t.id.as_str())
        .collect();
    let count_s = matches.len().to_string();
    let joined = matches.join(", ");
    state.i18n.get(
        "cmd.search_result",
        &[("query", &query), ("count", &count_s), ("matches", &joined)],
    )
}

fn cmd_set(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if args.is_empty() {
        return state.i18n.raw("cmd.set_usage");
    }

    // Two+ args: `/tags set <player> <tag_id|none> [color]` (admin / set.others)
    if args.len() >= 2 {
        if !has_perm(inv, "alonsotags.set.others") {
            return bundle.config.messages.no_permission.clone();
        }
        let target_name = args[0];
        let tag_arg = args[1];
        let color_arg = args.get(2).copied();

        let (target_uuid, resolved_name) = match resolve_target_player(state, target_name) {
            Some(pair) => pair,
            None => return bundle.config.messages.invalid_player.clone(),
        };

        if tag_arg.eq_ignore_ascii_case("none") || tag_arg.eq_ignore_ascii_case("null") {
            let _ = state
                .storage
                .clear_selected_tag(target_uuid, Some(&resolved_name));
            return bundle
                .config
                .messages
                .set_target_clear
                .replace("{PLAYER}", &resolved_name);
        }

        let Some(tag) = bundle.get_tag(tag_arg) else {
            return bundle.config.messages.set_invalid_tag.clone();
        };
        let _ = state.storage.set_selected_tag(
            target_uuid,
            Some(&resolved_name),
            &tag.id,
            color_arg,
        );
        return bundle
            .config
            .messages
            .set_target_tag
            .replace("{PLAYER}", &resolved_name);
    }

    // Single arg: `/tags set <tag_id>` (self)
    let Sender::Player(uuid) = inv.sender() else {
        return state.i18n.raw("cmd.set_console_usage");
    };
    if !has_perm(inv, "alonsotags.use") {
        return bundle.config.messages.no_permission.clone();
    }
    let tag_arg = args[0];
    if tag_arg.eq_ignore_ascii_case("none") || tag_arg.eq_ignore_ascii_case("null") {
        return cmd_clear(state, inv, bundle, &[]);
    }
    let Some(tag) = bundle.get_tag(tag_arg) else {
        return bundle.config.messages.set_invalid_tag.clone();
    };

    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let data = state.storage.get_cached(std_uuid);
    let perms = HostPermissionChecker::new(uuid);
    if !player_has_tag(tag, &data, &perms) && !has_perm(inv, "alonsotags.admin") {
        return tag.no_permission_message.clone();
    }

    let player_name = Player::new(uuid).name().unwrap_or_default();
    let color_code = bundle.resolve_color_code(tag, &data.selected_color);
    let rendered = apply_tag_color(&tag.tag, &color_code);
    let rendered_name = apply_tag_color(&tag.displayname, &color_code);

    execute_tag_commands(
        uuid,
        &player_name,
        &tag.select_commands.pre,
        &tag.id,
        &rendered,
        &rendered_name,
        tag.price,
    );
    let _ = state
        .storage
        .set_selected_tag(std_uuid, Some(&player_name), &tag.id, None);
    execute_tag_commands(
        uuid,
        &player_name,
        &tag.select_commands.post,
        &tag.id,
        &rendered,
        &rendered_name,
        tag.price,
    );

    bundle
        .config
        .messages
        .tag_selected
        .replace("{TAG}", &rendered)
        .replace("{TAG_NAME}", &rendered_name)
}

fn cmd_clear(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if let Some(&target_name) = args.first() {
        if !has_perm(inv, "alonsotags.set.others") {
            return bundle.config.messages.no_permission.clone();
        }
        let Some((target_uuid, resolved_name)) = resolve_target_player(state, target_name) else {
            return bundle.config.messages.invalid_player.clone();
        };
        let data = state.storage.get_cached(target_uuid);
        if !data.has_active_tag() {
            return bundle
                .config
                .messages
                .set_target_no_tag
                .replace("{PLAYER}", &resolved_name);
        }
        let _ = state
            .storage
            .clear_selected_tag(target_uuid, Some(&resolved_name));
        return bundle
            .config
            .messages
            .set_target_clear
            .replace("{PLAYER}", &resolved_name);
    }

    let Sender::Player(uuid) = inv.sender() else {
        return state.i18n.raw("cmd.clear_console_usage");
    };
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let data = state.storage.get_cached(std_uuid);
    if !data.has_active_tag() {
        return bundle.config.messages.tag_not_selected.clone();
    }
    let name = Player::new(uuid).name().unwrap_or_default();
    let _ = state.storage.clear_selected_tag(std_uuid, Some(&name));
    bundle.config.messages.tag_cleared.clone()
}

fn cmd_color(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        let ids: Vec<&str> = bundle.colors.iter().map(|c| c.id.as_str()).collect();
        let count_s = ids.len().to_string();
        let joined = ids.join(", ");
        return state
            .i18n
            .get("cmd.colors_console", &[("count", &count_s), ("colors", &joined)]);
    };
    if !has_perm(inv, "alonsotags.colors") {
        return bundle.config.messages.no_permission.clone();
    }

    let Some(&color_id) = args.first() else {
        let st = Arc::clone(state);
        if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
            if let Err(err) = open_colors_gui(&st, pctx, uuid, uuid, None) {
                let err_s = err.to_string();
                let _ = Player::new(uuid).send(to_text(
                    &st.i18n.get("errors.open_colors_gui_failed", &[("err", &err_s)]),
                ));
            }
            Ok(())
        }) {
            let err_s = e.to_string();
            return state
                .i18n
                .get("errors.open_colors_gui_failed", &[("err", &err_s)]);
        }
        return String::new();
    };

    let Some(color_def) = bundle.get_color(color_id) else {
        let valid: Vec<&str> = bundle.colors.iter().map(|c| c.id.as_str()).collect();
        let avail = valid.join(", ");
        return state
            .i18n
            .get("errors.unknown_color", &[("color", color_id), ("available", &avail)]);
    };

    let perms = HostPermissionChecker::new(uuid);
    if !player_has_color(color_def, &perms) && !has_perm(inv, "alonsotags.admin") {
        return color_def.no_permission_message.clone();
    }

    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let name = Player::new(uuid).name().unwrap_or_default();
    let _ = state
        .storage
        .set_selected_color(std_uuid, Some(&name), &color_def.id);
    let updated = state.storage.get_cached(std_uuid);
    let preview = render_active_tag(bundle, &updated).unwrap_or_default();
    if preview.is_empty() {
        state
            .i18n
            .get("cmd.color_selected", &[("color", &color_def.name)])
    } else {
        state.i18n.get(
            "cmd.color_selected_preview",
            &[("color", &color_def.name), ("preview", &preview)],
        )
    }
}

fn cmd_buy(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return state.i18n.raw("errors.only_player_buy");
    };
    let Some(&tag_id) = args.first() else {
        return state.i18n.raw("cmd.buy_usage");
    };
    let Some(tag) = bundle.get_tag(tag_id) else {
        return bundle.config.messages.set_invalid_tag.clone();
    };

    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let data = state.storage.get_cached(std_uuid);
    let perms = HostPermissionChecker::new(uuid);
    if player_has_tag(tag, &data, &perms) {
        return state.i18n.get("cmd.buy_already_owned", &[("id", &tag.id)]);
    }
    if !tag.is_purchasable() {
        return tag.no_permission_message.clone();
    }

    match economy::charge_for_tag(Some(ctx), uuid, tag) {
        PurchaseOutcome::Ok => {
            let name = Player::new(uuid).name().unwrap_or_default();
            let _ = state
                .storage
                .add_purchased_tag(std_uuid, Some(&name), &tag.id);
            let _ = state
                .storage
                .set_selected_tag(std_uuid, Some(&name), &tag.id, None);
            let color_code = bundle.resolve_color_code(tag, &data.selected_color);
            let rendered = apply_tag_color(&tag.tag, &color_code);
            let rendered_name = apply_tag_color(&tag.displayname, &color_code);
            execute_tag_commands(
                uuid,
                &name,
                &tag.purchase_commands,
                &tag.id,
                &rendered,
                &rendered_name,
                tag.price,
            );
            bundle
                .config
                .messages
                .tag_purchased
                .replace("{PRICE}", &format_price(tag.price))
                .replace("{TAG}", &rendered)
                .replace("{TAG_NAME}", &rendered_name)
        }
        PurchaseOutcome::InsufficientFunds => tag
            .not_enough_money_message
            .replace("{PRICE}", &format_price(tag.price)),
        PurchaseOutcome::Unavailable => bundle.config.messages.currency_not_available.clone(),
    }
}

fn cmd_give(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    if !has_perm(inv, "alonsotags.admin") {
        return bundle.config.messages.no_permission.clone();
    }
    if args.len() < 2 {
        return state.i18n.raw("cmd.give_usage");
    }
    let Some((target_uuid, target_name)) = resolve_target_player(state, args[0]) else {
        return bundle.config.messages.invalid_player.clone();
    };
    let Some(tag) = bundle.get_tag(args[1]) else {
        return bundle.config.messages.set_invalid_tag.clone();
    };
    let _ = state
        .storage
        .add_purchased_tag(target_uuid, Some(&target_name), &tag.id);
    state
        .i18n
        .get("cmd.give_ok", &[("id", &tag.id), ("player", &target_name)])
}

fn cmd_custom_tag(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    sub: &str,
    args: &[&str],
) -> String {
    let is_admin_cmd = sub == "setcustomtag" && has_perm(inv, "alonsotags.admin");
    if is_admin_cmd && args.len() >= 2 {
        let Some((target_uuid, target_name)) = resolve_target_player(state, args[0]) else {
            return bundle.config.messages.invalid_player.clone();
        };
        let raw_tag = args[1..].join(" ");
        return apply_custom_tag(state, bundle, target_uuid, &target_name, &raw_tag, true);
    }

    let Sender::Player(uuid) = inv.sender() else {
        return bundle.config.messages.set_custom_usage_admin.clone();
    };
    if !has_perm(inv, &bundle.config.permissions.custom_tag) {
        return bundle.config.messages.no_permission.clone();
    }
    if args.is_empty() {
        return bundle.config.messages.set_custom_usage.clone();
    }
    let raw_tag = args.join(" ");
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(uuid));
    let name = Player::new(uuid).name().unwrap_or_default();
    apply_custom_tag(state, bundle, std_uuid, &name, &raw_tag, false)
}

fn apply_custom_tag(
    state: &Arc<RuntimeState>,
    bundle: &LoadedBundle,
    target_uuid: StdUuid,
    target_name: &str,
    raw_tag: &str,
    bypass_blacklist: bool,
) -> String {
    let cleaned = raw_tag.trim().trim_matches('"');
    let validated = if bypass_blacklist {
        if cleaned.is_empty() {
            CustomTagValidation::InvalidLength(0)
        } else {
            CustomTagValidation::Valid(cleaned.to_owned())
        }
    } else {
        validate_custom_tag(cleaned, &bundle.config.custom_tag)
    };

    match validated {
        CustomTagValidation::Valid(processed) => {
            let _ = state
                .storage
                .set_custom_tag(target_uuid, Some(target_name), &processed, None);
            format!(
                "{} &7({processed}&7)",
                bundle.config.messages.set_custom_to_target
            )
        }
        CustomTagValidation::InvalidLength(_) => state.i18n.raw("errors.custom_tag_length"),
        CustomTagValidation::BlockedWords(words) => bundle
            .config
            .messages
            .set_custom_disabled_words
            .replace("{WORDS}", &words.join(", ")),
    }
}

fn cmd_info(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
    args: &[&str],
) -> String {
    let tag_id = if let Some(&id) = args.first() {
        id.to_owned()
    } else if let Sender::Player(uuid) = inv.sender() {
        let data = state
            .storage
            .get_cached(StdUuid::from_bytes(uuid_to_bytes(uuid)));
        if !data.has_active_tag() {
            return bundle.config.messages.tag_not_selected.clone();
        }
        if data.is_using_custom_tag() {
            return state.i18n.get(
                "cmd.info_custom",
                &[
                    ("tag", &data.custom_tag),
                    ("title", &data.custom_recognition_title),
                ],
            );
        }
        data.selected_tag
    } else {
        return state.i18n.raw("cmd.info_usage");
    };

    let Some(tag) = bundle.get_tag(&tag_id) else {
        return bundle.config.messages.set_invalid_tag.clone();
    };
    let preview = apply_tag_color(&tag.tag, &tag.default_color);
    let display = apply_tag_color(&tag.displayname, &tag.default_color);
    let price = format_price(tag.price);
    let cost_type = format!("{:?}", tag.cost.kind);
    let dyeable = tag.dyeable.to_string();
    let desc = if tag.description.is_empty() {
        state.i18n.raw("cmd.info_none")
    } else {
        tag.description.join(" ")
    };
    state.i18n.get(
        "cmd.info_detail",
        &[
            ("id", &tag.id),
            ("preview", &preview),
            ("display", &display),
            ("perm", &tag.permission),
            ("price", &price),
            ("cost_type", &cost_type),
            ("dyeable", &dyeable),
            ("default_color", &tag.default_color),
            ("desc", &desc),
        ],
    )
}

fn cmd_reload(
    state: &Arc<RuntimeState>,
    inv: &Invocation<'_>,
    bundle: &LoadedBundle,
) -> String {
    if !has_perm(inv, "alonsotags.reload") {
        return bundle.config.messages.no_permission.clone();
    }
    match state.reload() {
        Ok(fresh) => {
            let tags_s = fresh.tags.len().to_string();
            let new_tags_s = fresh.new_tags.len().to_string();
            let colors_s = fresh.colors.len().to_string();
            state.i18n.get(
                "cmd.reload_ok",
                &[
                    ("reloaded", &fresh.config.messages.reloaded),
                    ("tags", &tags_s),
                    ("new_tags", &new_tags_s),
                    ("colors", &colors_s),
                ],
            )
        }
        Err(e) => {
            let err_s = e.to_string();
            state.i18n.get("errors.reload_failed", &[("err", &err_s)])
        }
    }
}

fn format_status(state: &Arc<RuntimeState>) -> String {
    let b = state.bundle();
    let config_dir = b.config_dir.display().to_string();
    let db_path = b.db_path.display().to_string();
    let players = state.storage.player_count().to_string();
    let tags = b.tags.len().to_string();
    let new_tags = b.new_tags.len().to_string();
    let colors = b.colors.len().to_string();
    let sessions = state.sessions.len().to_string();
    let warnings = b.warnings.len().to_string();
    state.i18n.get(
        "cmd.status",
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("config_dir", &config_dir),
            ("db_path", &db_path),
            ("players", &players),
            ("tags", &tags),
            ("new_tags", &new_tags),
            ("colors", &colors),
            ("sessions", &sessions),
            ("warnings", &warnings),
        ],
    )
}

fn format_help(state: &Arc<RuntimeState>, bundle: &LoadedBundle, is_admin: bool) -> String {
    let lines = if is_admin {
        &bundle.config.messages.help_admin
    } else {
        &bundle.config.messages.help_user
    };
    let mut out = state
        .i18n
        .get("help.header", &[("version", env!("CARGO_PKG_VERSION"))]);
    for line in lines {
        out.push('\n');
        out.push_str(line);
    }
    out
}

fn resolve_target_player(state: &RuntimeState, name: &str) -> Option<(StdUuid, String)> {
    if let Ok(online) = Player::find(name) {
        let u = StdUuid::from_bytes(uuid_to_bytes(online.uuid()));
        let resolved_name = online.name().unwrap_or_else(|_| name.to_owned());
        return Some((u, resolved_name));
    }
    if let Ok(parsed) = StdUuid::parse_str(name) {
        let data = state.storage.get_cached(parsed);
        return Some((parsed, data.playername));
    }
    state
        .storage
        .find_uuid_by_name(name)
        .map(|u| (u, state.storage.get_cached(u).playername))
}

fn suggest_args(state: &Arc<RuntimeState>, remaining: &str) -> Vec<String> {
    let subs = [
        "open",
        "list",
        "search",
        "set",
        "clear",
        "remove",
        "color",
        "buy",
        "give",
        "customtag",
        "info",
        "reload",
        "status",
        "version",
        "help",
    ];
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return subs
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }

    let tail = if remaining.ends_with(' ') {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();
    let bundle = state.bundle();

    match parts[0].to_ascii_lowercase().as_str() {
        "buy" | "info" => bundle
            .tags
            .iter()
            .filter(|t| t.id.to_ascii_lowercase().starts_with(&tail))
            .map(|t| t.id.clone())
            .collect(),
        "color" | "colors" => bundle
            .colors
            .iter()
            .filter(|c| c.enabled && c.id.to_ascii_lowercase().starts_with(&tail))
            .map(|c| c.id.clone())
            .collect(),
        "set" => {
            if parts.len() == 1 || (parts.len() == 2 && !remaining.ends_with(' ')) {
                let mut opts: Vec<String> = bundle
                    .tags
                    .iter()
                    .filter(|t| t.id.to_ascii_lowercase().starts_with(&tail))
                    .map(|t| t.id.clone())
                    .collect();
                if let Ok(online) = Player::online() {
                    for p in online {
                        if let Ok(n) = p.name()
                            && n.to_ascii_lowercase().starts_with(&tail)
                        {
                            opts.push(n);
                        }
                    }
                }
                opts
            } else {
                bundle
                    .tags
                    .iter()
                    .filter(|t| t.id.to_ascii_lowercase().starts_with(&tail))
                    .map(|t| t.id.clone())
                    .collect()
            }
        }
        "give" | "open" | "clear" | "remove" => {
            if parts.len() <= 2 && !(parts.len() == 2 && remaining.ends_with(' ')) {
                Player::online()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|p| p.name().ok())
                    .filter(|n| n.to_ascii_lowercase().starts_with(&tail))
                    .collect()
            } else if parts[0].eq_ignore_ascii_case("give") {
                bundle
                    .tags
                    .iter()
                    .filter(|t| t.id.to_ascii_lowercase().starts_with(&tail))
                    .map(|t| t.id.clone())
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}
