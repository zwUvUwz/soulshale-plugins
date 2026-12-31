//! Interactive Chest GUIs for `shopgui` powered by `abi_support::menu::OpenMenuTracker`:
//! - **Main Shop Menu** (all enabled visible sections with configured icons & slots)
//! - **Paginated Section Shop Menu** (buy/sell prices, stock/limit lore, left/right click to buy/sell)
//! - **Buy / Sell Quantity Screen** (+1/+16/+32, -1/-16/-32, Confirm, Max/All) with atomic
//!   `ECONOMY` / `pointledger.v1` / `EXP` / `LEVELS` charge & payout, inventory space check,
//!   dynamic stock & sell-limit SQLite updates, and optional `transaction-log.txt` append.
//! - **SellGUI** (drop items in; sells all sellable items on close and returns unsold items).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, LockedSlots, Menu, Player, Uuid, event, raw};
use uuid::Uuid as StdUuid;

use crate::config::{ShopBundle, ShopItem, ShopSection};
use crate::economy::{self, TxOutcome};
use crate::service;
use crate::storage::{ShopStorage, append_transaction_log, compute_dynamic_price};
use crate::text::{normalize_item_id, to_text};

/// Items displayed per page in a 6-row section shop menu (rows 1..=5).
pub const ITEMS_PER_PAGE: usize = 45;

/// Active view type inside a tracked `shopgui` session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// Main shop section selector.
    MainMenu,
    /// Paginated section item browser.
    Section {
        /// Section id.
        section_id: String,
        /// 0-based page index.
        page: usize,
    },
    /// Cross-section search results menu.
    Search {
        /// Query text shown in the title.
        query: String,
    },
    /// Quantity adjustment screen for buying or selling a single item.
    Quantity {
        /// Section id.
        section_id: String,
        /// Item composite key (`Section:page1:1`).
        item_key: String,
        /// `true` = buying, `false` = selling.
        is_buy: bool,
        /// Selected quantity (1..=64).
        amount: u32,
        /// Origin page inside section.
        return_page: usize,
    },
    /// Drop-to-sell SellGUI menu.
    SellGui,
}

/// Click action bound to a specific GUI slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotAction {
    /// Open a section at page 0.
    OpenSection(String),
    /// Open buy/sell quantity screen for `item_key`.
    OpenItem {
        /// Item composite key.
        item_key: String,
        /// `true` for buy screen, `false` for sell screen.
        is_buy: bool,
    },
    /// Navigate to a specific page in the current section.
    SetPage(usize),
    /// Return to Main Menu.
    BackToMain,
    /// Return to parent section page.
    BackToSection {
        /// Section id.
        section_id: String,
        /// 0-based page index.
        page: usize,
    },
    /// Change quantity in the Buy/Sell screen by `delta` (`i32`).
    AdjustAmount(i32),
    /// Set quantity to max allowed (64 or remaining stock/inventory count).
    SetMax,
    /// Confirm the buy/sell transaction.
    ConfirmTx,
    /// Close the inventory.
    Close,
    /// Open SellGUI.
    OpenSellGui,
}

/// Per-player session state stored in [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct ShopSession {
    /// Active view.
    pub kind: MenuKind,
    /// Inventory slot count (`rows * 9`).
    pub menu_size: u32,
    /// Slot -> bound action mapping.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Shared concurrent runtime state owned by [`crate::ShopGui`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory.
    pub data_dir: PathBuf,
    /// Hot-reloadable config/sections/items bundle.
    pub bundle: Arc<RwLock<Arc<ShopBundle>>>,
    /// Persistent SQLite WAL storage.
    pub storage: Arc<ShopStorage>,
    /// Per-player open chest GUI tracker.
    pub sessions: OpenMenuTracker<ShopSession>,
}

impl RuntimeState {
    /// Returns a cheap snapshot of the currently loaded [`ShopBundle`].
    #[must_use]
    pub fn bundle(&self) -> Arc<ShopBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml`, language files, `sections/*.yml`, and `shops/*.yml`.
    pub fn reload(&self) -> crate::error::ShopResult<Arc<ShopBundle>> {
        let dir = ShopBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(ShopBundle::load_from_dir(&dir)?);
        *self.bundle.write() = Arc::clone(&fresh);
        service::set_global_bundle(Arc::clone(&fresh));
        Ok(fresh)
    }
}

/// Builds a simple labeled GUI [`ItemStack`] falling back to `minecraft:paper` if material id is unknown.
fn build_gui_stack(material: &str, amount: u32, name: &str, lore: &[String]) -> Option<ItemStack> {
    let item_id = normalize_item_id(material);
    let stack = ItemStack::of(&item_id, amount.clamp(1, 64))
        .or_else(|_| ItemStack::of("minecraft:paper", amount.clamp(1, 64)))
        .ok()?;
    let mut meta = ItemMeta::new();
    if !name.is_empty() {
        meta = meta.name(to_text(name));
    }
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }
    Some(stack)
}

/// Computes effective unit buy/sell price applying dynamic pricing if enabled.
#[must_use]
pub fn effective_prices(
    bundle: &ShopBundle,
    storage: &ShopStorage,
    item: &ShopItem,
) -> (f64, f64) {
    let dp = &bundle.config.dynamic_pricing;
    if !item.uses_dynamic_pricing(dp.enabled) {
        return (item.buy_price, item.sell_price);
    }
    let default_stock = (dp.max_stock / 2).max(dp.min_stock);
    let stock = storage
        .get_dynamic_stock(&item.db_key, default_stock)
        .unwrap_or(default_stock);
    let buy = if item.can_buy() {
        compute_dynamic_price(item.buy_price, stock, dp.buy_price_scaling, dp)
    } else {
        item.buy_price
    };
    let sell = if item.can_sell() {
        compute_dynamic_price(item.sell_price, stock, dp.sell_price_scaling, dp)
    } else {
        item.sell_price
    };
    (buy, sell)
}

/// Opens the Main Shop Menu listing all enabled visible sections.
pub fn open_main_menu(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let bundle = state.bundle();
    let rows = bundle.config.main_menu_rows.clamp(2, 6);
    let menu_size = rows * 9;
    let title = bundle
        .config
        .msg("inventory-main-shop-title", "&8&lServer Shop");

    let mut menu = Menu::chest(rows, to_text(title));
    let mut slot_actions = HashMap::new();

    if bundle.config.main_menu_fill_enabled
        && let Some(filler) = build_gui_stack(&bundle.config.main_menu_fill_material, 1, " ", &[])
    {
        for s in 0..menu_size {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(s, copy);
            }
        }
    }

    let content_limit = menu_size.saturating_sub(9);
    for section in bundle.visible_sections() {
        let mut target_slot = section
            .slot
            .map(|s| s.saturating_sub(1))
            .filter(|&s| s < content_limit && !slot_actions.contains_key(&s));
        if target_slot.is_none() {
            target_slot = (0..content_limit).find(|s| !slot_actions.contains_key(s));
        }
        let Some(slot) = target_slot else {
            continue;
        };
        let mut lore = section.lore.clone();
        lore.push(format!("&7Items: &f{}", section.items.len()));
        lore.push("&eClick to browse!".to_owned());
        if let Some(stack) =
            build_gui_stack(&section.icon_material, 1, &section.display_name, &lore)
        {
            menu = menu.set(slot, stack);
            slot_actions.insert(slot, SlotAction::OpenSection(section.id.clone()));
        }
    }

    // Bottom navigation bar
    let nav_start = menu_size.saturating_sub(9);
    if let Some(sell_btn) = build_gui_stack(
        "EMERALD",
        1,
        "&a&lSellGUI",
        &["&7Click to open the quick-sell menu.".to_owned()],
    ) {
        menu = menu.set(nav_start + 4, sell_btn);
        slot_actions.insert(nav_start + 4, SlotAction::OpenSellGui);
    }
    if let Some(close_btn) = build_gui_stack("BARRIER", 1, "&c&lClose", &[]) {
        menu = menu.set(nav_start + 8, close_btn);
        slot_actions.insert(nav_start + 8, SlotAction::Close);
    }

    let menu_type = format!("minecraft:generic_9x{rows}");
    let cid = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        cid,
        "shopgui_main",
        menu_type,
        ShopSession {
            kind: MenuKind::MainMenu,
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens a paginated section menu.
pub fn open_section_menu(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    section_id: &str,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let Some(section) = bundle.find_section(section_id).cloned() else {
        let _ = Player::new(viewer).send(to_text(&format!("&cUnknown shop section: {section_id}")));
        return Ok(());
    };
    let rows = 6u32;
    let menu_size = rows * 9;
    let total_pages = section.items.len().div_ceil(ITEMS_PER_PAGE).max(1);
    let clamped_page = page.min(total_pages - 1);
    let start = clamped_page * ITEMS_PER_PAGE;
    let end = (start + ITEMS_PER_PAGE).min(section.items.len());

    let base_title = if section.title.is_empty() {
        &section.display_name
    } else {
        &section.title
    };
    let title = format!(
        "{} &8({}/{})",
        base_title.replace("%page%", &(clamped_page + 1).to_string()).replace("%pages%", &total_pages.to_string()),
        clamped_page + 1,
        total_pages
    );
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    for (offset, item) in section.items[start..end].iter().enumerate() {
        let slot = offset as u32;
        let currency = bundle.effective_currency(&section, item);
        let (buy_p, sell_p) = effective_prices(&bundle, &state.storage, item);
        let mut lore = Vec::new();
        if item.can_buy() {
            lore.push(format!("&aLeft-Click to Buy: &f{}", currency.format(buy_p)));
        } else {
            lore.push("&7Cannot be bought".to_owned());
        }
        if item.can_sell() {
            lore.push(format!("&6Right-Click to Sell: &f{}", currency.format(sell_p)));
        } else {
            lore.push("&7Cannot be sold".to_owned());
        }
        if let Some(max_s) = item.stock_limit {
            let rem = state
                .storage
                .get_item_stock(&item.db_key)
                .ok()
                .flatten()
                .unwrap_or(max_s);
            lore.push(format!("&8Stock: {rem}/{max_s}"));
        }
        if let Some(lim) = item.sell_limit {
            let rem = state
                .storage
                .get_sell_limit(&item.db_key)
                .ok()
                .flatten()
                .unwrap_or(lim);
            lore.push(format!("&8Sell limit left: {rem}/{lim}"));
        }
        for line in &item.lore {
            lore.push(line.clone());
        }
        if let Some(stack) =
            build_gui_stack(&item.material, item.amount, &item.effective_name(), &lore)
        {
            menu = menu.set(slot, stack);
            slot_actions.insert(
                slot,
                SlotAction::OpenItem {
                    item_key: item.db_key.clone(),
                    is_buy: item.can_buy(),
                },
            );
        }
    }

    // Bottom navigation bar
    let nav_start = 45u32;
    if let Some(filler) = build_gui_stack("GRAY_STAINED_GLASS_PANE", 1, " ", &[]) {
        for s in nav_start..menu_size {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(s, copy);
            }
        }
    }
    if clamped_page > 0
        && let Some(prev) = build_gui_stack("ARROW", 1, "&ePrevious Page", &[])
    {
        menu = menu.set(nav_start + 3, prev);
        slot_actions.insert(nav_start + 3, SlotAction::SetPage(clamped_page - 1));
    }
    if let Some(info) = build_gui_stack(
        "NETHER_STAR",
        1,
        &format!("&fPage {}/{}", clamped_page + 1, total_pages),
        &[],
    ) {
        menu = menu.set(nav_start + 4, info);
    }
    if clamped_page + 1 < total_pages
        && let Some(next) = build_gui_stack("ARROW", 1, "&eNext Page", &[])
    {
        menu = menu.set(nav_start + 5, next);
        slot_actions.insert(nav_start + 5, SlotAction::SetPage(clamped_page + 1));
    }
    if let Some(back) = build_gui_stack("BARRIER", 1, "&cBack to Main Menu", &[]) {
        menu = menu.set(nav_start + 8, back);
        slot_actions.insert(nav_start + 8, SlotAction::BackToMain);
    }

    let cid = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        cid,
        "shopgui_section",
        "minecraft:generic_9x6",
        ShopSession {
            kind: MenuKind::Section {
                section_id: section.id,
                page: clamped_page,
            },
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens search results matching `query` across all enabled shop sections.
pub fn open_search_menu(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    query: &str,
) -> Result<()> {
    let bundle = state.bundle();
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return open_main_menu(state, ctx, viewer);
    }
    let mut matches: Vec<(&ShopSection, &ShopItem)> = Vec::new();
    for section in bundle.sections.values() {
        if !section.enable {
            continue;
        }
        for item in &section.items {
            let mat_match = item.material.to_ascii_lowercase().contains(&needle);
            let name_match = crate::text::strip_color_codes(&item.effective_name())
                .to_ascii_lowercase()
                .contains(&needle);
            if mat_match || name_match {
                matches.push((section, item));
                if matches.len() >= ITEMS_PER_PAGE {
                    break;
                }
            }
        }
        if matches.len() >= ITEMS_PER_PAGE {
            break;
        }
    }
    if matches.is_empty() {
        let _ = Player::new(viewer).send(to_text(&format!(
            "&cNo shop items matched '&f{query}&c'."
        )));
        return Ok(());
    }

    let rows = 6u32;
    let menu_size = rows * 9;
    let title = format!(
        "{} &8('{}')",
        bundle
            .config
            .msg("shopsearch-result-title", "&8&lSearch result"),
        query
    );
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    for (offset, (section, item)) in matches.into_iter().enumerate() {
        let slot = offset as u32;
        let currency = bundle.effective_currency(section, item);
        let (buy_p, sell_p) = effective_prices(&bundle, &state.storage, item);
        let mut lore = vec![format!("&8Section: {}", section.id)];
        if item.can_buy() {
            lore.push(format!("&aLeft-Click to Buy: &f{}", currency.format(buy_p)));
        }
        if item.can_sell() {
            lore.push(format!("&6Right-Click to Sell: &f{}", currency.format(sell_p)));
        }
        if let Some(stack) =
            build_gui_stack(&item.material, item.amount, &item.effective_name(), &lore)
        {
            menu = menu.set(slot, stack);
            slot_actions.insert(
                slot,
                SlotAction::OpenItem {
                    item_key: item.db_key.clone(),
                    is_buy: item.can_buy(),
                },
            );
        }
    }

    let nav_start = 45u32;
    if let Some(filler) = build_gui_stack("GRAY_STAINED_GLASS_PANE", 1, " ", &[]) {
        for s in nav_start..menu_size {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(s, copy);
            }
        }
    }
    if let Some(back) = build_gui_stack("BARRIER", 1, "&cBack to Main Menu", &[]) {
        menu = menu.set(nav_start + 8, back);
        slot_actions.insert(nav_start + 8, SlotAction::BackToMain);
    }

    let cid = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        cid,
        "shopgui_search",
        "minecraft:generic_9x6",
        ShopSession {
            kind: MenuKind::Search {
                query: query.trim().to_owned(),
            },
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the Buy / Sell Quantity confirmation screen.
pub fn open_quantity_menu(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    item_key: &str,
    is_buy: bool,
    amount: u32,
    return_page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let Some((section, item)) = bundle.find_item_by_key(item_key) else {
        return Ok(());
    };
    let section_id = section.id.clone();
    let currency = bundle.effective_currency(section, item);
    let (buy_p, sell_p) = effective_prices(&bundle, &state.storage, item);
    let qty = amount.clamp(1, 64);
    let unit_price = if is_buy { buy_p } else { sell_p };
    let total = unit_price * f64::from(qty);

    let title = if is_buy {
        format!("&8Buying &a&l> &r&8{}", item.effective_name())
    } else {
        format!("&8Selling &c&l> &r&8{}", item.effective_name())
    };
    let rows = 5u32;
    let menu_size = rows * 9;
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions = HashMap::new();

    if let Some(filler) = build_gui_stack("GRAY_STAINED_GLASS_PANE", 1, " ", &[]) {
        for s in 0..menu_size {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(s, copy);
            }
        }
    }

    let confirm_label = if is_buy {
        "&aClick to purchase"
    } else {
        "&aClick to sell"
    };
    if let Some(confirm) = build_gui_stack(
        "PAPER",
        1,
        confirm_label,
        &[
            format!("&7Amount: &fx{qty}"),
            format!("&7Total: &e{}", currency.format(total)),
        ],
    ) {
        menu = menu.set(13, confirm);
        slot_actions.insert(13, SlotAction::ConfirmTx);
    }

    if let Some(preview) = build_gui_stack(
        &item.material,
        qty,
        &item.effective_name(),
        &[format!("&5x{qty}")],
    ) {
        menu = menu.set(22, preview);
    }

    let adjustments: &[(u32, u32, &str, &str, i32)] = &[
        (19, 32, "MAGENTA_STAINED_GLASS_PANE", "&5-32", -32),
        (20, 16, "MAGENTA_STAINED_GLASS_PANE", "&5-16", -16),
        (21, 1, "MAGENTA_STAINED_GLASS_PANE", "&5-1", -1),
        (23, 1, "LIGHT_BLUE_STAINED_GLASS_PANE", "&b+1", 1),
        (24, 16, "LIGHT_BLUE_STAINED_GLASS_PANE", "&b+16", 16),
        (25, 32, "LIGHT_BLUE_STAINED_GLASS_PANE", "&b+32", 32),
    ];
    for &(slot, stack_n, mat, label, delta) in adjustments {
        if let Some(btn) = build_gui_stack(mat, stack_n, label, &[]) {
            menu = menu.set(slot, btn);
            slot_actions.insert(slot, SlotAction::AdjustAmount(delta));
        }
    }

    if let Some(max_btn) = build_gui_stack(
        if is_buy { "CHEST" } else { "EMERALD" },
        1,
        if is_buy { "&cSet Max (64)" } else { "&cSet Max / Sell All" },
        &[],
    ) {
        menu = menu.set(31, max_btn);
        slot_actions.insert(31, SlotAction::SetMax);
    }

    if let Some(back) = build_gui_stack("ARROW", 1, "&cBack", &[]) {
        menu = menu.set(44, back);
        slot_actions.insert(
            44,
            SlotAction::BackToSection {
                section_id: section_id.clone(),
                page: return_page,
            },
        );
    }

    let cid = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        cid,
        "shopgui_tx",
        "minecraft:generic_9x5",
        ShopSession {
            kind: MenuKind::Quantity {
                section_id,
                item_key: item_key.to_owned(),
                is_buy,
                amount: qty,
                return_page,
            },
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the `/sellgui` drop-to-sell menu.
pub fn open_sell_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let bundle = state.bundle();
    let rows = bundle.config.sell_gui_rows.clamp(1, 6);
    let menu_size = rows * 9;
    let title = bundle.config.msg("inventory-sellgui-title", "&8&lSellGUI");
    let mut menu = Menu::chest(rows, to_text(title));
    let mut slot_actions = HashMap::new();

    if let Some(info) = build_gui_stack(
        "NETHER_STAR",
        1,
        "&a&lSellGUI",
        &[
            "&7Drop items inside and close to sell.".to_owned(),
            "&eUnsellable items are returned.".to_owned(),
        ],
    ) {
        let info_slot = menu_size.saturating_sub(5);
        menu = menu.set(info_slot, info);
        slot_actions.insert(info_slot, SlotAction::Close);
    }

    let menu_type = format!("minecraft:generic_9x{rows}");
    let cid = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        cid,
        "shopgui_sellgui",
        menu_type,
        ShopSession {
            kind: MenuKind::SellGui,
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Executes a single buy or sell transaction for `viewer`.
pub fn execute_transaction(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    item_key: &str,
    is_buy: bool,
    amount: u32,
) -> String {
    let bundle = state.bundle();
    let Some((section, item)) = bundle.find_item_by_key(item_key) else {
        return "&cItem no longer exists in shop.".to_owned();
    };
    if let Some(ref perm) = item.permission
        && !raw::commands::has_permission(viewer, perm).unwrap_or(false)
        && !raw::commands::has_permission(viewer, "economyshopgui.admin").unwrap_or(false)
    {
        return "&cYou do not have permission for this item.".to_owned();
    }

    let qty = amount.clamp(1, 64);
    let currency = bundle.effective_currency(section, item);
    let (buy_p, sell_p) = effective_prices(&bundle, &state.storage, item);
    let player_name = Player::new(viewer).name().unwrap_or_else(|_| "unknown".to_owned());
    let uuid_str = StdUuid::from_bytes(uuid_to_bytes(viewer)).to_string();

    if is_buy {
        if !item.can_buy() {
            return "&cThis item cannot be bought.".to_owned();
        }
        let total = buy_p * f64::from(qty);
        if !total.is_finite() || total < 0.0 {
            return "&cInvalid shop price configured.".to_owned();
        }
        // Ensure inventory can fit the item (skip if command-only item).
        if item.buy_commands.is_empty() {
            let norm = normalize_item_id(&item.material);
            let Ok(stack) = ItemStack::of(&norm, qty) else {
                return "&cFailed to create item stack.".to_owned();
            };
            if !has_inventory_space(ctx, viewer, &stack) {
                return "&cNot enough inventory space!".to_owned();
            }
        } else if !economy::is_safe_player_name(&player_name) {
            return "&cInvalid player name for command execution.".to_owned();
        }

        // Atomically reserve stock limits BEFORE withdrawing currency.
        let mut reserved_global = false;
        if let Some(max_s) = item.stock_limit {
            match state
                .storage
                .try_consume_item_stock(&item.db_key, max_s, i64::from(qty))
            {
                Ok(None) => reserved_global = true,
                Ok(Some(rem)) => return format!("&cOut of stock! Remaining: {rem}"),
                Err(e) => {
                    soulshale_plugin::warn!("shopgui: stock check failed for {}: {e}", item.db_key);
                    return "&cShop storage error; purchase cancelled.".to_owned();
                }
            }
        }
        let mut reserved_player = false;
        if let Some(max_ps) = item.player_stock_limit {
            match state.storage.try_consume_player_stock(
                &item.db_key,
                &uuid_str,
                max_ps,
                i64::from(qty),
            ) {
                Ok(None) => reserved_player = true,
                Ok(Some(rem)) => {
                    if reserved_global && let Some(max_s) = item.stock_limit {
                        let _ = state.storage.refund_item_stock(&item.db_key, max_s, i64::from(qty));
                    }
                    return format!("&cPersonal stock limit reached! Remaining: {rem}");
                }
                Err(e) => {
                    if reserved_global && let Some(max_s) = item.stock_limit {
                        let _ = state.storage.refund_item_stock(&item.db_key, max_s, i64::from(qty));
                    }
                    soulshale_plugin::warn!("shopgui: player stock check failed for {}: {e}", item.db_key);
                    return "&cShop storage error; purchase cancelled.".to_owned();
                }
            }
        }

        let refund_stock = || {
            if reserved_global && let Some(max_s) = item.stock_limit {
                let _ = state.storage.refund_item_stock(&item.db_key, max_s, i64::from(qty));
            }
            if reserved_player && let Some(max_ps) = item.player_stock_limit {
                let _ = state.storage.refund_player_stock(&item.db_key, &uuid_str, max_ps, i64::from(qty));
            }
        };

        match economy::withdraw(Some(ctx), viewer, currency, total) {
            TxOutcome::Ok => {}
            TxOutcome::InsufficientFunds => {
                refund_stock();
                return format!("&cInsufficient funds! Need {}.", currency.format(total));
            }
            TxOutcome::Unavailable => {
                refund_stock();
                return "&cConfigured economy provider is unavailable.".to_owned();
            }
        }

        if item.buy_commands.is_empty() {
            let norm = normalize_item_id(&item.material);
            let give_res = ItemStack::of(&norm, qty).and_then(|stack| ctx.player(viewer).give(&stack));
            if let Err(e) = give_res {
                soulshale_plugin::warn!("shopgui: give failed for {player_name} ({norm} x{qty}): {e}");
                let refund_res = economy::deposit(viewer, currency, total);
                if refund_res != TxOutcome::Ok {
                    soulshale_plugin::error!(
                        "shopgui: CRITICAL refund failed after give error for {player_name}: {total} {:?}",
                        currency
                    );
                }
                refund_stock();
                return "&cInventory delivery failed; purchase refunded.".to_owned();
            }
        } else {
            let mut failed = false;
            for cmd in &item.buy_commands {
                let rendered = cmd
                    .trim_start_matches('/')
                    .replace("%player%", &player_name)
                    .replace("%amount%", &qty.to_string());
                if let Err(e) = soulshale_plugin::run_console(&rendered) {
                    soulshale_plugin::warn!("shopgui: buy command failed '{rendered}': {e}");
                    failed = true;
                }
            }
            if failed {
                soulshale_plugin::warn!(
                    "shopgui: one or more buy commands failed for {player_name} on {}",
                    item.db_key
                );
            }
        }

        if item.uses_dynamic_pricing(bundle.config.dynamic_pricing.enabled)
            && let Err(e) = state.storage.adjust_dynamic_stock(
                &item.db_key,
                -i64::from(qty),
                &bundle.config.dynamic_pricing,
            )
        {
            soulshale_plugin::warn!("shopgui: dynamic stock adjust failed: {e}");
        }
        if bundle.config.transaction_log {
            append_transaction_log(
                &bundle.transaction_log_path,
                &player_name,
                "BOUGHT",
                &item.db_key,
                qty,
                total,
            );
        }
        format!(
            "&aBought &fx{qty} {} &afor &e{}&a!",
            item.effective_name(),
            currency.format(total)
        )
    } else {
        if !item.can_sell() {
            return "&cThis item cannot be sold.".to_owned();
        }
        if !sell_p.is_finite() || sell_p < 0.0 {
            return "&cInvalid sell price configured.".to_owned();
        }
        // Check available items first so we don't reserve more limit than we can sell.
        let norm = normalize_item_id(&item.material);
        let available = count_player_items(ctx, viewer, &norm);
        let target_qty = available.min(qty);
        if target_qty == 0 {
            return format!("&cYou don't have any {} to sell!", item.effective_name());
        }

        let mut reserved_global = false;
        if let Some(lim) = item.sell_limit {
            match state
                .storage
                .try_consume_sell_limit(&item.db_key, lim, i64::from(target_qty))
            {
                Ok(None) => reserved_global = true,
                Ok(Some(rem)) => return format!("&cGlobal sell limit reached! Remaining: {rem}"),
                Err(e) => {
                    soulshale_plugin::warn!("shopgui: sell limit check failed: {e}");
                    return "&cShop storage error; sale cancelled.".to_owned();
                }
            }
        }
        let mut reserved_player = false;
        if let Some(plim) = item.player_sell_limit {
            match state.storage.try_consume_player_sell_limit(
                &item.db_key,
                &uuid_str,
                plim,
                i64::from(target_qty),
            ) {
                Ok(None) => reserved_player = true,
                Ok(Some(rem)) => {
                    if reserved_global && let Some(lim) = item.sell_limit {
                        let _ = state.storage.refund_sell_limit(&item.db_key, lim, i64::from(target_qty));
                    }
                    return format!("&cYour sell limit is reached! Remaining: {rem}");
                }
                Err(e) => {
                    if reserved_global && let Some(lim) = item.sell_limit {
                        let _ = state.storage.refund_sell_limit(&item.db_key, lim, i64::from(target_qty));
                    }
                    soulshale_plugin::warn!("shopgui: player sell limit check failed: {e}");
                    return "&cShop storage error; sale cancelled.".to_owned();
                }
            }
        }

        let refund_limits = |n: i64| {
            if n <= 0 {
                return;
            }
            if reserved_global && let Some(lim) = item.sell_limit {
                let _ = state.storage.refund_sell_limit(&item.db_key, lim, n);
            }
            if reserved_player && let Some(plim) = item.player_sell_limit {
                let _ = state.storage.refund_player_sell_limit(&item.db_key, &uuid_str, plim, n);
            }
        };

        let removed = remove_player_items(ctx, viewer, &norm, target_qty);
        if removed == 0 {
            refund_limits(i64::from(target_qty));
            return format!("&cYou don't have any {} to sell!", item.effective_name());
        }
        if removed < target_qty {
            refund_limits(i64::from(target_qty - removed));
        }

        let total = sell_p * f64::from(removed);
        if !total.is_finite() || total < 0.0 {
            if let Ok(stack) = ItemStack::of(&norm, removed) {
                let _ = ctx.player(viewer).give(&stack);
            }
            refund_limits(i64::from(removed));
            return "&cInvalid payout computed; items refunded.".to_owned();
        }
        match economy::deposit(viewer, currency, total) {
            TxOutcome::Ok => {}
            _ => {
                // Refund items & limits on payout failure
                if let Ok(stack) = ItemStack::of(&norm, removed)
                    && let Err(e) = ctx.player(viewer).give(&stack)
                {
                    soulshale_plugin::error!(
                        "shopgui: CRITICAL failed to refund {norm} x{removed} to {player_name}: {e}"
                    );
                }
                refund_limits(i64::from(removed));
                return "&cEconomy provider unavailable; items refunded.".to_owned();
            }
        }

        for cmd in &item.sell_commands {
            if !economy::is_safe_player_name(&player_name) {
                break;
            }
            let rendered = cmd
                .trim_start_matches('/')
                .replace("%player%", &player_name)
                .replace("%amount%", &removed.to_string());
            if let Err(e) = soulshale_plugin::run_console(&rendered) {
                soulshale_plugin::warn!("shopgui: sell command failed '{rendered}': {e}");
            }
        }

        if item.uses_dynamic_pricing(bundle.config.dynamic_pricing.enabled)
            && let Err(e) = state.storage.adjust_dynamic_stock(
                &item.db_key,
                i64::from(removed),
                &bundle.config.dynamic_pricing,
            )
        {
            soulshale_plugin::warn!("shopgui: dynamic stock adjust failed: {e}");
        }
        if bundle.config.transaction_log {
            append_transaction_log(
                &bundle.transaction_log_path,
                &player_name,
                "SOLD",
                &item.db_key,
                removed,
                total,
            );
        }
        format!(
            "&aSold &fx{removed} {} &afor &e{}&a!",
            item.effective_name(),
            currency.format(total)
        )
    }
}

/// Best-effort check for empty slot space in player inventory (fails closed on read errors).
fn has_inventory_space(ctx: &Ctx<'_>, viewer: Uuid, _stack: &ItemStack) -> bool {
    let p_mut = ctx.player(viewer);
    for slot_idx in 0u32..36 {
        let slot_name = format!("container.{slot_idx}");
        if let Ok(s) = p_mut.slot(&slot_name)
            && s.is_empty()
        {
            return true;
        }
    }
    false
}

/// Processes items placed inside `/sellgui` when the player closes the menu:
/// clears each sellable slot FIRST, enforces item permissions & sell limits atomically,
/// deposits currency only after verified removal, and returns/restores unsold or failed items.
fn process_sell_gui_close(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    menu_size: u32,
) {
    let info_slot = menu_size.saturating_sub(5);
    let bundle = state.bundle();
    let p_mut = ctx.player(viewer);
    let player_name = Player::new(viewer).name().unwrap_or_else(|_| "unknown".to_owned());
    let uuid_str = StdUuid::from_bytes(uuid_to_bytes(viewer)).to_string();
    let mut totals_by_currency: Vec<(crate::config::CurrencyKind, f64)> = Vec::new();
    let mut total_sold = 0u32;
    let mut returned = 0u32;
    let mut to_return: Vec<ItemStack> = Vec::new();
    let mut read_failed = false;
    let mut slot_totals: HashMap<&str, (u32, f64, &ShopItem)> = HashMap::new();
    let Ok(air) = ItemStack::of("minecraft:air", 1) else {
        soulshale_plugin::error!("shopgui: SellGUI failed to construct minecraft:air; aborting sell");
        return;
    };

    for slot in 0..menu_size {
        if slot == info_slot {
            continue;
        }
        let stack = match p_mut.menu_slot(slot) {
            Ok(s) => s,
            Err(e) => {
                if !read_failed {
                    soulshale_plugin::warn!(
                        "shopgui: SellGUI could not read slot {slot} during InventoryClose: {e}"
                    );
                    read_failed = true;
                }
                continue;
            }
        };
        if stack.is_empty() {
            continue;
        }
        let Ok(item_id) = stack.kind().and_then(|k| k.name()) else {
            to_return.push(stack);
            continue;
        };
        let qty = stack.count().unwrap_or(0);
        if qty == 0 {
            continue;
        }
        let Some((section, shop_item)) = bundle.best_sell_item(&item_id) else {
            to_return.push(stack);
            continue;
        };
        // Enforce item-level permission just like execute_transaction.
        if let Some(ref perm) = shop_item.permission
            && !raw::commands::has_permission(viewer, perm).unwrap_or(false)
            && !raw::commands::has_permission(viewer, "economyshopgui.admin").unwrap_or(false)
        {
            to_return.push(stack);
            continue;
        }

        let currency = bundle.effective_currency(section, shop_item);
        let (_, sell_p) = effective_prices(&bundle, &state.storage, shop_item);
        let payout = sell_p * f64::from(qty);
        if !sell_p.is_finite() || sell_p < 0.0 || !payout.is_finite() || payout < 0.0 {
            to_return.push(stack);
            continue;
        }

        // Reserve sell limits atomically BEFORE clearing slot / paying out.
        let mut reserved_global = false;
        if let Some(lim) = shop_item.sell_limit {
            match state
                .storage
                .try_consume_sell_limit(&shop_item.db_key, lim, i64::from(qty))
            {
                Ok(None) => reserved_global = true,
                _ => {
                    to_return.push(stack);
                    continue;
                }
            }
        }
        let mut reserved_player = false;
        if let Some(plim) = shop_item.player_sell_limit {
            match state.storage.try_consume_player_sell_limit(
                &shop_item.db_key,
                &uuid_str,
                plim,
                i64::from(qty),
            ) {
                Ok(None) => reserved_player = true,
                _ => {
                    if reserved_global && let Some(lim) = shop_item.sell_limit {
                        let _ = state.storage.refund_sell_limit(&shop_item.db_key, lim, i64::from(qty));
                    }
                    to_return.push(stack);
                    continue;
                }
            }
        }
        let refund_limits = || {
            if reserved_global && let Some(lim) = shop_item.sell_limit {
                let _ = state.storage.refund_sell_limit(&shop_item.db_key, lim, i64::from(qty));
            }
            if reserved_player && let Some(plim) = shop_item.player_sell_limit {
                let _ = state.storage.refund_player_sell_limit(&shop_item.db_key, &uuid_str, plim, i64::from(qty));
            }
        };

        // Clear the menu slot FIRST and verify success before paying out (prevents item+money dupe).
        if let Err(e) = p_mut.set_menu_slot(slot, &air) {
            soulshale_plugin::warn!("shopgui: SellGUI failed to clear slot {slot}: {e}");
            refund_limits();
            continue;
        }

        match economy::deposit(viewer, currency, payout) {
            TxOutcome::Ok => {
                if let Some((_, sum)) = totals_by_currency.iter_mut().find(|(c, _)| c == currency) {
                    *sum += payout;
                } else {
                    totals_by_currency.push((currency.clone(), payout));
                }
                total_sold = total_sold.saturating_add(qty);
                let agg = slot_totals
                    .entry(shop_item.db_key.as_str())
                    .or_insert((0, 0.0, shop_item));
                agg.0 = agg.0.saturating_add(qty);
                agg.1 += payout;
            }
            _ => {
                // Slot was already cleared; refund limits and return item to player.
                refund_limits();
                to_return.push(stack);
            }
        }
    }

    for (qty, payout, shop_item) in slot_totals.values() {
        if shop_item.uses_dynamic_pricing(bundle.config.dynamic_pricing.enabled)
            && let Err(e) = state.storage.adjust_dynamic_stock(
                &shop_item.db_key,
                i64::from(*qty),
                &bundle.config.dynamic_pricing,
            )
        {
            soulshale_plugin::warn!("shopgui: SellGUI dynamic stock adjust failed: {e}");
        }
        if bundle.config.transaction_log {
            append_transaction_log(
                &bundle.transaction_log_path,
                &player_name,
                "SOLD",
                &shop_item.db_key,
                *qty,
                *payout,
            );
        }
    }

    if !to_return.is_empty() {
        // Preserve full NBT/components via SNBT when deferring returns across the tick boundary.
        let mut return_items: Vec<(String, Option<(String, u32)>)> =
            Vec::with_capacity(to_return.len());
        for stack in &to_return {
            let count = stack.count().unwrap_or(1).max(1);
            returned = returned.saturating_add(count);
            let snbt = stack.to_snbt().ok();
            let fallback = stack.kind().and_then(|k| k.name()).ok().map(|id| (id, count));
            if let Some(s) = snbt {
                return_items.push((s, fallback));
            } else if let Some((id, c)) = fallback {
                return_items.push((String::new(), Some((id, c))));
            }
        }
        abi_support::menu::defer_on_player(viewer, move |pctx| {
            let pm = pctx.player(viewer);
            for (snbt, fallback) in return_items {
                let stack_opt = if !snbt.is_empty() {
                    ItemStack::from_snbt(&snbt).ok()
                } else {
                    None
                }
                .or_else(|| fallback.as_ref().and_then(|(id, c)| ItemStack::of(id, *c).ok()));
                if let Some(s) = stack_opt
                    && let Err(e) = pm.give(&s)
                {
                    soulshale_plugin::warn!("shopgui: SellGUI failed to return item: {e}");
                }
            }
            Ok(())
        });
    }

    if total_sold > 0 {
        let payout_summary = if totals_by_currency.is_empty() {
            bundle.config.default_currency.format(0.0)
        } else {
            totals_by_currency
                .iter()
                .map(|(cur, amt)| cur.format(*amt))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let msg = bundle
            .config
            .msg(
                "sell-confirmation-multiple-items",
                "&aYou have successfully sold &1%amount% &aitems for &c%amounttopay%",
            )
            .replace("%amount%", &total_sold.to_string())
            .replace("%amounttopay%", &payout_summary);
        let _ = Player::new(viewer).send(to_text(&msg));
    }
    if returned > 0 {
        let msg = bundle
            .config
            .msg(
                "sellgui-returned-unsellable",
                "&eReturned &f%amount% &eunsellable item(s) to your inventory.",
            )
            .replace("%amount%", &returned.to_string());
        let _ = Player::new(viewer).send(to_text(&msg));
    }
}

/// Counts and directly removes up to `target` items matching `item_id` from `viewer`'s inventory
/// via verified `set_slot` calls, returning the EXACT number removed.
pub fn remove_player_items(ctx: &Ctx<'_>, viewer: Uuid, item_id: &str, target: u32) -> u32 {
    if target == 0 {
        return 0;
    }
    let norm = normalize_item_id(item_id);
    let Ok(air) = ItemStack::of("minecraft:air", 1) else {
        return 0;
    };
    let p_mut = ctx.player(viewer);
    let mut remaining = target;
    let mut removed = 0u32;

    for slot_idx in 0u32..36 {
        if remaining == 0 {
            break;
        }
        let slot_name = format!("container.{slot_idx}");
        let Ok(s) = p_mut.slot(&slot_name) else {
            continue;
        };
        if s.is_empty() {
            continue;
        }
        let Ok(name) = s.kind().and_then(|k| k.name()) else {
            continue;
        };
        if normalize_item_id(&name) != norm {
            continue;
        }
        let Ok(count) = s.count() else {
            continue;
        };
        if count == 0 {
            continue;
        }
        let take = count.min(remaining);
        let left = count - take;
        let write_res = if left == 0 {
            p_mut.set_slot(&slot_name, &air)
        } else {
            let replacement = if let Ok(cloned) = s.try_clone() {
                if cloned.set_count(left).is_ok() {
                    cloned
                } else {
                    match ItemStack::of(&norm, left) {
                        Ok(st) => st,
                        Err(_) => continue,
                    }
                }
            } else {
                match ItemStack::of(&norm, left) {
                    Ok(st) => st,
                    Err(_) => continue,
                }
            };
            p_mut.set_slot(&slot_name, &replacement)
        };
        if write_res.is_ok() {
            removed = removed.saturating_add(take);
            remaining -= take;
        }
    }
    removed
}

/// Counts total items matching `item_id` in `viewer`'s main inventory slots.
#[must_use]
pub fn count_player_items(ctx: &Ctx<'_>, viewer: Uuid, item_id: &str) -> u32 {
    let norm = normalize_item_id(item_id);
    let p_mut = ctx.player(viewer);
    let mut total = 0u32;
    for slot_idx in 0u32..36 {
        let slot_name = format!("container.{slot_idx}");
        if let Ok(s) = p_mut.slot(&slot_name)
            && !s.is_empty()
            && let Ok(name) = s.kind().and_then(|k| k.name())
            && normalize_item_id(&name) == norm
        {
            total = total.saturating_add(s.count().unwrap_or(0));
        }
    }
    total
}

/// Registers inventory click, drag, and close listeners for `shopgui`.
pub fn register_events(load: &mut Load<crate::ShopGui, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if !plugin.state.sessions.matches_menu_type(viewer, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.state.sessions.get_cloned(viewer) else {
            return Ok(());
        };
        if matches!(session.data.kind, MenuKind::SellGui) {
            let info_slot = session.data.menu_size.saturating_sub(5);
            if e.slot() >= 0 && (e.slot() as u32) == info_slot {
                e.cancel();
                let st = Arc::clone(&plugin.state);
                let menu_size = session.data.menu_size;
                let cid = session.container_id;
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    // Process SellGUI explicitly before close_menu() because InventoryClose uses `.skip_own()`.
                    if st.sessions.close_if_container(viewer, cid).is_some() {
                        process_sell_gui_close(&st, pctx, viewer, menu_size);
                    }
                    let _ = pctx.player(viewer).close_menu();
                    Ok(())
                });
            }
            return Ok(());
        }
        LockedSlots::top(session.data.menu_size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let Some(action) = session.data.slot_actions.get(&slot).cloned() else {
            return Ok(());
        };
        let is_right_click = e.button() == 1;
        let _is_shift_click = e.click() == click::QUICK_MOVE;

        match action {
            SlotAction::OpenSection(sec_id) => {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_section_menu(&st, pctx, viewer, &sec_id, 0);
                    Ok(())
                });
            }
            SlotAction::OpenItem { item_key, is_buy } => {
                let mode_buy = if is_right_click { false } else { is_buy };
                let ret_page = match &session.data.kind {
                    MenuKind::Section { page, .. } => *page,
                    _ => 0,
                };
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_quantity_menu(&st, pctx, viewer, &item_key, mode_buy, 1, ret_page);
                    Ok(())
                });
            }
            SlotAction::SetPage(p) => {
                if let MenuKind::Section { section_id, .. } = &session.data.kind {
                    let st = Arc::clone(&plugin.state);
                    let sec = section_id.clone();
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = open_section_menu(&st, pctx, viewer, &sec, p);
                        Ok(())
                    });
                }
            }
            SlotAction::BackToMain => {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_main_menu(&st, pctx, viewer);
                    Ok(())
                });
            }
            SlotAction::BackToSection { section_id, page } => {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_section_menu(&st, pctx, viewer, &section_id, page);
                    Ok(())
                });
            }
            SlotAction::AdjustAmount(delta) => {
                if let MenuKind::Quantity {
                    item_key,
                    is_buy,
                    amount,
                    return_page,
                    ..
                } = &session.data.kind
                {
                    let next = (*amount as i32 + delta).clamp(1, 64) as u32;
                    let st = Arc::clone(&plugin.state);
                    let ik = item_key.clone();
                    let ib = *is_buy;
                    let rp = *return_page;
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = open_quantity_menu(&st, pctx, viewer, &ik, ib, next, rp);
                        Ok(())
                    });
                }
            }
            SlotAction::SetMax => {
                if let MenuKind::Quantity {
                    item_key,
                    is_buy,
                    return_page,
                    ..
                } = &session.data.kind
                {
                    let max_qty = if *is_buy {
                        64
                    } else {
                        plugin
                            .state
                            .bundle()
                            .find_item_by_key(item_key)
                            .map_or(1, |(_, item)| count_player_items(ctx, viewer, &item.material).clamp(1, 64))
                    };
                    let st = Arc::clone(&plugin.state);
                    let ik = item_key.clone();
                    let ib = *is_buy;
                    let rp = *return_page;
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let _ = open_quantity_menu(&st, pctx, viewer, &ik, ib, max_qty, rp);
                        Ok(())
                    });
                }
            }
            SlotAction::ConfirmTx => {
                if let MenuKind::Quantity {
                    item_key,
                    is_buy,
                    amount,
                    ..
                } = &session.data.kind
                {
                    let st = Arc::clone(&plugin.state);
                    let ik = item_key.clone();
                    let ib = *is_buy;
                    let qty = *amount;
                    abi_support::menu::defer_on_player(viewer, move |pctx| {
                        let msg = execute_transaction(&st, pctx, viewer, &ik, ib, qty);
                        let _ = Player::new(viewer).send(to_text(&msg));
                        Ok(())
                    });
                }
            }
            SlotAction::OpenSellGui => {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_sell_gui(&st, pctx, viewer);
                    Ok(())
                });
            }
            SlotAction::Close => {
                abi_support::menu::defer_close_menu(viewer);
                plugin.state.sessions.close(viewer);
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, e| {
        let viewer = e.player();
        let Some(closed) = plugin.state.sessions.close_if_container(viewer, e.container()) else {
            return Ok(());
        };
        if matches!(closed.data.kind, MenuKind::SellGui) {
            process_sell_gui_close(&plugin.state, ctx, viewer, closed.data.menu_size);
        }
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.sessions.close(e.player());
        Ok(())
    })?;

    let _ = std::mem::size_of::<ShopSection>();
    Ok(())
}
