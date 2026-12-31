//! Commands and permissions for `shopgui`:
//! - `/shop [section]` (alias `/market`)
//! - `/sellall [hand|inventory|all]`
//! - `/sellgui`
//! - `/sg` (`/shopgui`: `reload`, `status`, `version`, `giveitem`, `dynamicpricing`, `resetstock`)

use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Player, Sender, raw};

use crate::ShopGui;
use crate::gui::{
    RuntimeState, count_player_items, execute_transaction, open_main_menu, open_search_menu,
    open_section_menu, open_sell_gui,
};
use crate::text::{normalize_item_id, to_text};

fn has_perm(inv: &Invocation<'_>, node: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            raw::commands::has_permission(uuid, node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "economyshopgui.admin").unwrap_or(false)
        }
        _ => true,
    }
}

/// Core permissions registered by `shopgui`.
pub const CORE_PERMISSIONS: &[(&str, PermissionDefault)] = &[
    ("economyshopgui.shop", PermissionDefault::True),
    ("economyshopgui.shop.*", PermissionDefault::True),
    ("economyshopgui.sellall", PermissionDefault::True),
    ("economyshopgui.sellallhand", PermissionDefault::True),
    ("economyshopgui.sellgui", PermissionDefault::True),
    ("economyshopgui.reload", PermissionDefault::Op),
    ("economyshopgui.admin", PermissionDefault::Op),
];

/// Registers static permissions with the Soulshale host.
pub fn register_permissions(load: &mut Load<ShopGui, Concurrent>) -> Result<()> {
    for &(node, default) in CORE_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers `/shop`, `/market`, `/sellall`, `/sellgui`, `/sg`, `/shopgui`.
pub fn register_commands(load: &mut Load<ShopGui, Concurrent>) -> Result<()> {
    for root in ["shop", "market"] {
        let cmd = Command::<ShopGui, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                handle_shop(&plugin.state, inv, None);
                Ok(1)
            })
            .then(
                Command::<ShopGui, Concurrent>::argument("section", ArgType::GreedyString)
                    .suggests(|plugin, _ctx, req| {
                        let prefix = req.remaining().trim().to_ascii_lowercase();
                        let b = plugin.state.bundle();
                        Ok(b.sections
                            .values()
                            .filter(|s| s.enable)
                            .map(|s| s.id.clone())
                            .filter(|id| id.to_ascii_lowercase().starts_with(&prefix))
                            .collect())
                    })
                    .executes(|plugin, _ctx, inv| {
                        let sec = inv.string("section").map(str::to_owned);
                        handle_shop(&plugin.state, inv, sec.as_deref());
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("shopgui skipped '/{root}': {e}");
        }
    }

    let sellall = Command::<ShopGui, Concurrent>::literal("sellall")
        .executes(|plugin, ctx, inv| {
            let reply = handle_sellall(&plugin.state, ctx, inv, "inventory");
            let _ = inv.reply(&to_text(&reply));
            Ok(1)
        })
        .then(
            Command::<ShopGui, Concurrent>::argument("mode", ArgType::GreedyString)
                .executes(|plugin, ctx, inv| {
                    let mode = inv.string("mode").unwrap_or("inventory");
                    let reply = handle_sellall(&plugin.state, ctx, inv, mode);
                    let _ = inv.reply(&to_text(&reply));
                    Ok(1)
                }),
        );
    let _ = load.command(sellall);

    let sellgui = Command::<ShopGui, Concurrent>::literal("sellgui").executes(|plugin, _ctx, inv| {
        match inv.sender() {
            Sender::Player(uuid) => {
                if !has_perm(inv, "economyshopgui.sellgui") {
                    let _ = inv.reply(&to_text("&cYou do not have permission to use /sellgui."));
                    return Ok(1);
                }
                let st = Arc::clone(&plugin.state);
                if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    if let Err(err) = open_sell_gui(&st, pctx, uuid) {
                        let _ = Player::new(uuid)
                            .send(to_text(&format!("&cFailed to open SellGUI: {err}")));
                    }
                    Ok(())
                }) {
                    let _ = inv.reply(&to_text(&format!("&cFailed to open SellGUI: {e}")));
                }
            }
            _ => {
                let _ = inv.reply(&to_text("&cOnly players can open /sellgui."));
            }
        }
        Ok(1)
    });
    let _ = load.command(sellgui);

    for root in ["sg", "shopgui"] {
        let cmd = Command::<ShopGui, Concurrent>::literal(root)
            .executes(|plugin, _ctx, inv| {
                let reply = handle_admin(&plugin.state, inv, "status");
                let _ = inv.reply(&to_text(&reply));
                Ok(1)
            })
            .then(
                Command::<ShopGui, Concurrent>::argument("args", ArgType::GreedyString)
                    .executes(|plugin, _ctx, inv| {
                        let args = inv.string("args").unwrap_or("status");
                        let reply = handle_admin(&plugin.state, inv, args);
                        let _ = inv.reply(&to_text(&reply));
                        Ok(1)
                    }),
            );
        if let Err(e) = load.command(cmd) {
            soulshale_plugin::warn!("shopgui skipped '/{root}': {e}");
        }
    }

    Ok(())
}

fn handle_shop(state: &Arc<RuntimeState>, inv: &Invocation<'_>, section: Option<&str>) {
    let Sender::Player(uuid) = inv.sender() else {
        let b = state.bundle();
        let _ = inv.reply(&to_text(&format!(
            "&eShopGui: {} sections, {} items loaded.",
            b.sections.len(),
            b.total_items
        )));
        return;
    };
    if !has_perm(inv, "economyshopgui.shop") {
        let _ = inv.reply(&to_text("&cYou do not have permission to open the shop."));
        return;
    }
    let st = Arc::clone(state);
    let sec_owned = section
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Err(e) = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
        let res = match sec_owned.as_deref() {
            Some(sec) => {
                if let Some(rest) = sec.strip_prefix("search ").or_else(|| sec.strip_prefix("SEARCH ")) {
                    open_search_menu(&st, pctx, uuid, rest.trim())
                } else {
                    open_section_menu(&st, pctx, uuid, sec, 0)
                }
            }
            None => open_main_menu(&st, pctx, uuid),
        };
        if let Err(err) = res {
            let _ = Player::new(uuid)
                .send(to_text(&format!("&cFailed to open shop menu: {err}")));
        }
        Ok(())
    }) {
        let _ = inv.reply(&to_text(&format!("&cFailed to open shop menu: {e}")));
    }
}

fn handle_sellall(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    mode: &str,
) -> String {
    let Sender::Player(uuid) = inv.sender() else {
        return "&cOnly players can use /sellall.".to_owned();
    };
    let m = mode.trim().to_ascii_lowercase();
    let is_hand = m == "hand";
    if is_hand && !has_perm(inv, "economyshopgui.sellallhand") {
        return "&cYou do not have permission for /sellall hand.".to_owned();
    }
    if !is_hand && !has_perm(inv, "economyshopgui.sellall") {
        return "&cYou do not have permission for /sellall.".to_owned();
    }

    let bundle = state.bundle();
    if is_hand {
        let Ok(held) = ctx.player(uuid).slot("weapon.mainhand") else {
            return "&cHold an item to sell.".to_owned();
        };
        if held.is_empty() {
            return "&cHold an item to sell.".to_owned();
        }
        let Ok(item_id) = held.kind().and_then(|k| k.name()) else {
            return "&cHold an item to sell.".to_owned();
        };
        let Some((_, shop_item)) = bundle.best_sell_item(&item_id) else {
            return "&cThis item cannot be sold in the shop.".to_owned();
        };
        let count = count_player_items(ctx, uuid, &item_id);
        if count == 0 {
            return "&cNo matching items found.".to_owned();
        }
        return execute_transaction(state, ctx, uuid, &shop_item.db_key, false, count);
    }

    // Inventory / all
    let p_mut = ctx.player(uuid);
    let mut sold_types = 0u32;
    let mut total_items = 0u32;
    let mut seen = std::collections::HashSet::new();
    for slot_idx in 0u32..36 {
        let slot_name = format!("container.{slot_idx}");
        let Ok(stack) = p_mut.slot(&slot_name) else {
            continue;
        };
        if stack.is_empty() {
            continue;
        }
        let Ok(raw_id) = stack.kind().and_then(|k| k.name()) else {
            continue;
        };
        let norm = normalize_item_id(&raw_id);
        if !seen.insert(norm.clone()) {
            continue;
        }
        if let Some((_, shop_item)) = bundle.best_sell_item(&norm) {
            let cnt = count_player_items(ctx, uuid, &norm);
            if cnt > 0 {
                let outcome = execute_transaction(state, ctx, uuid, &shop_item.db_key, false, cnt);
                if outcome.starts_with("&aSold ") {
                    sold_types += 1;
                    total_items += cnt;
                }
            }
        }
    }
    if sold_types == 0 {
        "&cNo sellable items found in your inventory.".to_owned()
    } else {
        format!("&aSold &fx{total_items} &aitems across &e{sold_types} &atype(s).")
    }
}

fn handle_admin(state: &Arc<RuntimeState>, inv: &Invocation<'_>, raw_args: &str) -> String {
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    let sub = parts.first().copied().unwrap_or("status").to_ascii_lowercase();

    match sub.as_str() {
        "version" => format!(
            "&aShopGui v{} &7(Native Rust Soulshale shop plugin)",
            env!("CARGO_PKG_VERSION")
        ),
        "status" => {
            let b = state.bundle();
            let enabled = b.sections.values().filter(|s| s.enable).count();
            let dyn_rows = state.storage.dynamic_stock_count().unwrap_or(0);
            format!(
                "&aShopGui Status: &f{enabled}/{} sections enabled, {} items, dynamicPricing={}, dynamicRows={dyn_rows}",
                b.sections.len(),
                b.total_items,
                b.config.dynamic_pricing.enabled
            )
        }
        "reload" => {
            if !has_perm(inv, "economyshopgui.reload") {
                return "&cNo permission.".to_owned();
            }
            match state.reload() {
                Ok(b) => format!(
                    "&aReloaded ShopGui: &f{} sections, {} items.",
                    b.sections.len(),
                    b.total_items
                ),
                Err(e) => format!("&cReload failed: {e}"),
            }
        }
        "resetstock" => {
            if !has_perm(inv, "economyshopgui.admin") {
                return "&cNo permission.".to_owned();
            }
            match state.storage.reset_all_stock() {
                Ok(n) => format!("&aCleared {n} stock/limit database row(s)."),
                Err(e) => format!("&cFailed to reset stock: {e}"),
            }
        }
        "dynamicpricing" => {
            if !has_perm(inv, "economyshopgui.admin") {
                return "&cNo permission.".to_owned();
            }
            let b = state.bundle();
            let rows = state.storage.dynamic_stock_count().unwrap_or(0);
            format!(
                "&bDynamic Pricing: enabled={}, buyScale={}%, sellScale={}%, maxStock={}, trackedItems={rows}",
                b.config.dynamic_pricing.enabled,
                b.config.dynamic_pricing.buy_price_scaling,
                b.config.dynamic_pricing.sell_price_scaling,
                b.config.dynamic_pricing.max_stock
            )
        }
        "giveitem" => {
            if !has_perm(inv, "economyshopgui.admin") {
                return "&cNo permission.".to_owned();
            }
            if parts.len() < 3 {
                return "&cUsage: /sg giveitem <player> <section:page:key> [amount]".to_owned();
            }
            let target_name = parts[1];
            if !crate::economy::is_safe_player_name(target_name) {
                return "&cInvalid player name.".to_owned();
            }
            let key = parts[2];
            let amt = parts.get(3).and_then(|s| s.parse::<u32>().ok()).unwrap_or(1).clamp(1, 64);
            let b = state.bundle();
            let Some((_, item)) = b.find_item_by_key(key) else {
                return format!("&cUnknown item key: {key}");
            };
            let norm = normalize_item_id(&item.material);
            if let Err(e) = soulshale_plugin::run_console(&format!("give {target_name} {norm} {amt}")) {
                return format!("&cFailed to give item: {e}");
            }
            format!("&aGave &fx{amt} {norm} &ato &e{target_name}&a.")
        }
        _ => "&eUsage: /sg <reload|status|version|giveitem|dynamicpricing|resetstock>".to_owned(),
    }
}
