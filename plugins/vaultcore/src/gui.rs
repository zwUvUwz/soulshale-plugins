//! Interactive `/pay`, player submenu, quick-pay, `/vault`, and `/loan` chest GUIs
//! tracked safely with [`abi_support::OpenMenuTracker`], plus chat amount prompts and
//! offline charge queue delivery.

use std::sync::Arc;

use abi_support::OpenMenuTracker;
use dashmap::DashMap;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ItemMeta, Profile};

use crate::VaultCore;
use crate::config::format_raw_micros;
use crate::ledger::{Ledger, LedgerError, parse_amount_micros};
use crate::storage::PendingChargeRow;

/// Preset quick-pay amounts (in whole currency units).
pub const QUICK_PAY_AMOUNTS: &[u64] = &[10, 50, 100, 500, 1_000, 5_000];

/// Active GUI screen tracked in `OpenMenuTracker`.
#[derive(Clone, Debug)]
pub enum GuiScreen {
    /// Paginated player list (`/pay`).
    PayMain {
        /// 0-indexed page number.
        page: usize,
        /// Ordered player `(uuid, name)` entries shown on this page, mapped by slot.
        slots: Vec<(u32, Uuid, String)>,
    },
    /// Player action submenu (`/pay <player>`).
    PayPlayer {
        /// Target player UUID.
        target: Uuid,
        /// Target player display name.
        target_name: String,
    },
    /// Quick-pay preset amounts submenu.
    PayQuick {
        /// Target player UUID.
        target: Uuid,
        /// Target player display name.
        target_name: String,
    },
    /// Root Vault menu (`/vault`).
    VaultMain,
    /// Loan menu (`/loan`).
    LoanMain,
}

/// Pending chat input prompt after clicking a GUI button.
#[derive(Clone, Debug)]
pub enum ChatPrompt {
    /// Waiting for an amount to pay `target`.
    Pay {
        /// Target player UUID.
        target: Uuid,
        /// Target player name.
        target_name: String,
    },
    /// Waiting for an amount to charge (request payment from) `target`.
    Charge {
        /// Target player UUID.
        target: Uuid,
        /// Target player name.
        target_name: String,
    },
    /// Waiting for loan amount to request (default 10 installments).
    LoanRequest,
    /// Waiting for amount (or `"all"`) to repay active loan.
    LoanRepay,
}

/// Coordinates GUIs, chat prompts, and offline charge queue operations.
#[derive(Debug)]
pub struct GuiManager {
    /// Active chest menu sessions keyed by player UUID.
    pub menus: OpenMenuTracker<GuiScreen>,
    /// Active chat input prompts keyed by player UUID.
    pub prompts: DashMap<u128, ChatPrompt>,
}

impl Default for GuiManager {
    fn default() -> Self {
        Self::new()
    }
}

impl GuiManager {
    /// Creates an empty GUI manager.
    pub fn new() -> Self {
        Self {
            menus: OpenMenuTracker::new(),
            prompts: DashMap::new(),
        }
    }

    /// Sets a pending chat prompt for `player`.
    pub fn set_prompt(&self, player: Uuid, prompt: ChatPrompt) {
        self.prompts.insert(player.to_u128(), prompt);
    }

    /// Takes and removes the pending chat prompt for `player`, if any.
    pub fn take_prompt(&self, player: Uuid) -> Option<ChatPrompt> {
        self.prompts.remove(&player.to_u128()).map(|(_, p)| p)
    }

    /// Clears all state associated with `player` (on disconnect).
    pub fn clear_player(&self, player: Uuid) {
        self.menus.close(player);
        self.prompts.remove(&player.to_u128());
    }
}

/// Validates pay/charge amount limits respecting bypass permissions.
pub fn check_pay_limits(
    ledger: &Ledger,
    amount_micros: i128,
    bypass_min: bool,
    bypass_max: bool,
) -> Result<(), (String, String)> {
    let limits = ledger.config().read().pay_limits.clone();
    if limits.min > 0.0 && !bypass_min {
        let min_micros = (limits.min * 10_000.0).round() as i128;
        if amount_micros < min_micros {
            return Err((
                "pay.amount_too_small".to_owned(),
                ledger.format_amount(min_micros),
            ));
        }
    }
    if limits.max > 0.0 && !bypass_max {
        let max_micros = (limits.max * 10_000.0).round() as i128;
        if amount_micros > max_micros {
            return Err((
                "pay.amount_too_large".to_owned(),
                ledger.format_amount(max_micros),
            ));
        }
    }
    Ok(())
}

/// Enqueues an offline payment charge request in SQLite.
pub fn queue_offline_charge(
    ledger: &Ledger,
    target_uuid: Uuid,
    target_name: &str,
    requester_uuid: Uuid,
    requester_name: &str,
    amount_micros: i128,
    world: &str,
) -> Result<i64, String> {
    let w = ledger.resolve_world(world);
    ledger.storage().insert_pending_charge(
        target_uuid,
        target_name,
        requester_uuid,
        requester_name,
        amount_micros,
        &w,
    )
}

/// Drains up to `pay_pending.max_on_join` pending charges for a joining player.
pub fn drain_charges_on_join(
    ledger: &Ledger,
    player_uuid: Uuid,
) -> Result<(Vec<PendingChargeRow>, usize), String> {
    let max_on_join = ledger.config().read().pay_pending.max_on_join.max(1);
    ledger
        .storage()
        .drain_pending_charges(player_uuid, max_on_join)
}

fn named_item(material: &str, name: Text, lore: Vec<Text>) -> Result<ItemStack> {
    let mut meta = ItemMeta::new().name(name);
    if !lore.is_empty() {
        meta = meta.lore(lore);
    }
    ItemStack::of(material, 1)?.with(&meta)
}

fn player_head(name: &str, display: Text, lore: Vec<Text>) -> Result<ItemStack> {
    let meta = ItemMeta::new()
        .name(display)
        .lore(lore)
        .profile(&Profile::named(name));
    ItemStack::of("minecraft:player_head", 1)?.with(&meta)
}

/// Opens the paginated `/pay` player-list chest GUI.
pub fn open_pay_main(plugin: &VaultCore, ctx: &Ctx<'_>, viewer: Uuid, page: usize) -> Result<()> {
    let msgs = plugin.messages.read().clone();
    open_pay_main_with(&plugin.ledger, &plugin.config, &msgs, &plugin.gui, ctx, viewer, page)
}

/// Opens the paginated `/pay` player-list chest GUI using owned `Arc` handles (safe inside `scheduler::run_on`).
pub fn open_pay_main_with(
    ledger: &Ledger,
    config: &parking_lot::RwLock<crate::config::VaultConfig>,
    msgs: &crate::config::Messages,
    gui: &GuiManager,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    page: usize,
) -> Result<()> {
    let (size_rows, show_self, title, prev_name, next_name) = {
        let cfg = config.read();
        (
            cfg.pay_menu.rows().max(2),
            cfg.pay_menu.show_self,
            msgs.text("pay.menu.title_main", &[]),
            msgs.text("pay.menu.nav.prev_name", &[]),
            msgs.text("pay.menu.nav.next_name", &[]),
        )
    };
    let total_slots = size_rows * 9;
    let content_slots = (total_slots - 9) as usize;
    let menu_type = format!("minecraft:generic_9x{size_rows}");

    let mut targets: Vec<(Uuid, String)> = Vec::new();
    for p in Player::online().unwrap_or_default() {
        if !show_self && p.uuid().to_u128() == viewer.to_u128() {
            continue;
        }
        let name = p
            .name()
            .ok()
            .or_else(|| ledger.name_of(p.uuid()))
            .unwrap_or_else(|| "Player".to_owned());
        targets.push((p.uuid(), name));
    }
    targets.sort_by_key(|a| a.1.to_ascii_lowercase());

    let total_pages = targets.len().div_ceil(content_slots).max(1);
    let page = page.min(total_pages - 1);
    let start = page * content_slots;

    let mut menu = Menu::chest(size_rows, title);
    let mut slot_map = Vec::new();
    for (i, (tu, tn)) in targets.iter().skip(start).take(content_slots).enumerate() {
        let slot = i as u32;
        let bal_str = ledger.format_amount(ledger.balance_micros(*tu, "").unwrap_or(0));
        if let Ok(item) = player_head(
            tn,
            Text::legacy(&format!("&e{tn}")),
            vec![balance_lore(&bal_str)],
        ) {
            menu = menu.set(slot, item);
            slot_map.push((slot, *tu, tn.clone()));
        }
    }

    let nav_base = total_slots - 9;
    if page > 0
        && let Ok(prev) = named_item("minecraft:arrow", prev_name, vec![])
    {
        menu = menu.set(nav_base, prev);
    }
    if page + 1 < total_pages
        && let Ok(next) = named_item("minecraft:arrow", next_name, vec![])
    {
        menu = menu.set(nav_base + 8, next);
    }

    let container = ctx.player(viewer).open(&menu)?;
    gui.menus.open(
        viewer,
        container,
        "pay_main",
        menu_type,
        GuiScreen::PayMain {
            page,
            slots: slot_map,
        },
    );
    Ok(())
}

/// Opens the `/pay <player>` action submenu (Pay / Quick Pay / Charge / View Balance / Back).
pub fn open_pay_player(
    plugin: &VaultCore,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
) -> Result<()> {
    let msgs = plugin.messages.read().clone();
    open_pay_player_with(&plugin.ledger, &msgs, &plugin.gui, ctx, viewer, target, target_name)
}

/// Opens the `/pay <player>` action submenu using owned handles (safe inside `scheduler::run_on`).
pub fn open_pay_player_with(
    ledger: &Ledger,
    msgs: &crate::config::Messages,
    gui: &GuiManager,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
) -> Result<()> {
    let target_bal = ledger.format_amount(ledger.balance_micros(target, "").unwrap_or(0));
    let (title, pay_item, quick_item, charge_item, view_item, loan_item, back_item) = (
        msgs.text("pay.menu.title_player", &[("player", &target_name)]),
        named_item(
            "minecraft:emerald",
            msgs.text("pay.menu.item.pay", &[]),
            vec![Text::legacy(&format!("&7Pay {target_name}"))],
        )?,
        named_item(
            "minecraft:gold_ingot",
            msgs.text("pay.menu.item.manual_amount", &[]),
            vec![Text::legacy("&7Quick preset amounts")],
        )?,
        named_item(
            "minecraft:paper",
            msgs.text("pay.menu.item.charge", &[]),
            vec![Text::legacy("&7Send a payment request")],
        )?,
        named_item(
            "minecraft:sunflower",
            msgs.text("pay.menu.item.view_balance", &[]),
            vec![Text::legacy(&format!("&7Balance: &6{target_bal}"))],
        )?,
        named_item(
            "minecraft:book",
            msgs.text("pay.menu.item.loan", &[]),
            vec![Text::legacy("&7Open your loan menu")],
        )?,
        named_item(
            "minecraft:barrier",
            msgs.text("pay.menu.item.back", &[]),
            vec![],
        )?,
    );

    let menu = Menu::chest(3, title)
        .set(10, pay_item)
        .set(12, quick_item)
        .set(14, charge_item)
        .set(16, view_item)
        .set(22, back_item)
        .set(26, loan_item);

    let container = ctx.player(viewer).open(&menu)?;
    gui.menus.open(
        viewer,
        container,
        "pay_player",
        "minecraft:generic_9x3",
        GuiScreen::PayPlayer {
            target,
            target_name,
        },
    );
    Ok(())
}

/// Opens the quick-pay preset amount menu.
pub fn open_pay_quick(
    plugin: &VaultCore,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
) -> Result<()> {
    let msgs = plugin.messages.read();
    open_pay_quick_with(
        &plugin.ledger,
        &plugin.config,
        &msgs,
        &plugin.gui,
        ctx,
        viewer,
        target,
        target_name,
    )
}

/// Opens the quick-pay preset amount menu using owned handles (safe inside `defer_on_player`).
#[allow(clippy::too_many_arguments)]
pub fn open_pay_quick_with(
    ledger: &Ledger,
    _config: &parking_lot::RwLock<crate::config::VaultConfig>,
    msgs: &crate::config::Messages,
    gui: &GuiManager,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
) -> Result<()> {
    let (title, back_item, custom_item) = (
        msgs.text("pay.menu.title_quick_pay", &[("player", &target_name)]),
        named_item(
            "minecraft:barrier",
            msgs.text("pay.menu.item.back", &[]),
            vec![],
        )?,
        named_item(
            "minecraft:name_tag",
            msgs.text("pay.menu.item.manual_amount", &[]),
            vec![Text::legacy("&7Type custom amount in chat")],
        )?,
    );
    let mut menu = Menu::chest(3, title);
    for (i, amt) in QUICK_PAY_AMOUNTS.iter().enumerate() {
        let formatted = ledger.format_amount((*amt as i128) * 10_000);
        let item = named_item(
            "minecraft:gold_nugget",
            Text::legacy(&format!("&6{formatted}")),
            vec![Text::legacy(&format!("&7Pay {target_name}"))],
        )?;
        menu = menu.set(10 + i as u32, item);
    }
    menu = menu.set(22, back_item).set(26, custom_item);
    let container = ctx.player(viewer).open(&menu)?;
    gui.menus.open(
        viewer,
        container,
        "pay_quick",
        "minecraft:generic_9x3",
        GuiScreen::PayQuick {
            target,
            target_name,
        },
    );
    Ok(())
}

/// Opens the root `/vc` menu.
pub fn open_vault_main(plugin: &VaultCore, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let msgs = plugin.messages.read().clone();
    open_vault_main_with(&msgs, &plugin.gui, ctx, viewer)
}

/// Opens the root `/vc` menu using owned handles (safe inside `scheduler::run_on`).
pub fn open_vault_main_with(
    msgs: &crate::config::Messages,
    gui: &GuiManager,
    ctx: &Ctx<'_>,
    viewer: Uuid,
) -> Result<()> {
    let (title, pay_item, loan_item, settings_item, reload_item, update_item) = (
        msgs.text("vaultcore.menu.title", &[]),
        named_item(
            "minecraft:emerald",
            msgs.text("vaultcore.menu.item.pay", &[]),
            vec![Text::legacy("&7Open the pay menu.")],
        )?,
        named_item(
            "minecraft:emerald_block",
            msgs.text("vaultcore.menu.item.loan", &[]),
            vec![Text::legacy("&7Request, view and pay loans.")],
        )?,
        named_item(
            "minecraft:comparator",
            msgs.text("vaultcore.menu.item.settings", &[]),
            vec![Text::legacy("&7Edit plugin settings in Vault/config.yml.")],
        )?,
        named_item(
            "minecraft:book",
            msgs.text("vaultcore.menu.item.reload", &[]),
            vec![Text::legacy("&7Reload config and messages.")],
        )?,
        named_item(
            "minecraft:nether_star",
            msgs.text("vaultcore.menu.item.update", &[]),
            vec![Text::legacy("&7Check plugin version.")],
        )?,
    );
    let menu = Menu::chest(3, title)
        .set(10, pay_item)
        .set(12, loan_item)
        .set(13, settings_item)
        .set(14, reload_item)
        .set(16, update_item);
    let container = ctx.player(viewer).open(&menu)?;
    gui.menus.open(
        viewer,
        container,
        "vault_main",
        "minecraft:generic_9x3",
        GuiScreen::VaultMain,
    );
    Ok(())
}

/// Opens the `/loan` menu.
pub fn open_loan_main(plugin: &VaultCore, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let msgs = plugin.messages.read().clone();
    open_loan_main_with(&msgs, &plugin.gui, ctx, viewer)
}

/// Opens the `/loan` menu using owned handles (safe inside `scheduler::run_on`).
pub fn open_loan_main_with(
    msgs: &crate::config::Messages,
    gui: &GuiManager,
    ctx: &Ctx<'_>,
    viewer: Uuid,
) -> Result<()> {
    let (title, req_item, status_item, pay_item, back_item) = (
        msgs.text("loan.menu.title", &[]),
        named_item(
            "minecraft:emerald",
            msgs.text("loan.menu.item.request", &[]),
            vec![Text::legacy("&7Type loan amount in chat.")],
        )?,
        named_item(
            "minecraft:paper",
            msgs.text("loan.menu.item.status", &[]),
            vec![Text::legacy("&7View active loan details.")],
        )?,
        named_item(
            "minecraft:gold_ingot",
            msgs.text("loan.menu.item.pay", &[]),
            vec![Text::legacy("&7Repay your active loan.")],
        )?,
        named_item(
            "minecraft:barrier",
            msgs.text("pay.menu.item.back", &[]),
            vec![],
        )?,
    );
    let menu = Menu::chest(3, title)
        .set(11, req_item)
        .set(13, status_item)
        .set(15, pay_item)
        .set(22, back_item);
    let container = ctx.player(viewer).open(&menu)?;
    gui.menus.open(
        viewer,
        container,
        "loan_main",
        "minecraft:generic_9x3",
        GuiScreen::LoanMain,
    );
    Ok(())
}

/// Handles `INVENTORY_CLICK` for tracked `vaultcore` menus.
pub fn handle_inventory_click(
    plugin: &VaultCore,
    _ctx: &Ctx<'_>,
    ev: &mut event::ClickEvent<'_>,
) -> Result<()> {
    let viewer = ev.player();
    if ev.flags() & soulshale_plugin::abi::events::menu_flag::PLUGIN == 0 {
        return Ok(());
    }
    if !plugin.gui.menus.matches_menu_type(viewer, ev.menu_type()) {
        return Ok(());
    }
    ev.cancel();
    let slot = ev.slot();
    if slot < 0 {
        return Ok(());
    }
    let slot = slot as u32;
    let Some(session) = plugin.gui.menus.get_cloned(viewer) else {
        return Ok(());
    };
    let nav_rows = plugin.config.read().pay_menu.rows().max(2);
    let nav_base = nav_rows * 9 - 9;
    let defer_pay_main = |page: usize| {
        let ledger = Arc::clone(&plugin.ledger);
        let cfg = Arc::clone(&plugin.config);
        let m = plugin.messages.read().clone();
        let gui = Arc::clone(&plugin.gui);
        abi_support::menu::defer_on_player(viewer, move |pctx| {
            let _ = open_pay_main_with(&ledger, &cfg, &m, &gui, pctx, viewer, page);
            Ok(())
        });
    };
    let defer_pay_player = |target: Uuid, target_name: String| {
        let ledger = Arc::clone(&plugin.ledger);
        let m = plugin.messages.read().clone();
        let gui = Arc::clone(&plugin.gui);
        abi_support::menu::defer_on_player(viewer, move |pctx| {
            let _ = open_pay_player_with(&ledger, &m, &gui, pctx, viewer, target, target_name);
            Ok(())
        });
    };
    let defer_loan_main = || {
        let m = plugin.messages.read().clone();
        let gui = Arc::clone(&plugin.gui);
        abi_support::menu::defer_on_player(viewer, move |pctx| {
            let _ = open_loan_main_with(&m, &gui, pctx, viewer);
            Ok(())
        });
    };

    match session.data {
        GuiScreen::PayMain { page, slots } => {
            if slot == nav_base && page > 0 {
                defer_pay_main(page - 1);
            } else if slot == nav_base + 8 {
                defer_pay_main(page + 1);
            } else if let Some((_, target, target_name)) =
                slots.into_iter().find(|(s, _, _)| *s == slot)
            {
                defer_pay_player(target, target_name);
            }
        }
        GuiScreen::PayPlayer {
            target,
            target_name,
        } => match slot {
            10 => {
                abi_support::menu::defer_close_menu(viewer);
                plugin.gui.set_prompt(
                    viewer,
                    ChatPrompt::Pay {
                        target,
                        target_name: target_name.clone(),
                    },
                );
                let msg = plugin.messages.read().text(
                    "pay.prompt.enter_amount_pay",
                    &[("player", &target_name), ("cancel", "cancel")],
                );
                let _ = Player::new(viewer).send(msg);
            }
            12 => {
                let m = plugin.messages.read().clone();
                let gui = Arc::clone(&plugin.gui);
                let cfg = Arc::clone(&plugin.config);
                let ledger = Arc::clone(&plugin.ledger);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_pay_quick_with(&ledger, &cfg, &m, &gui, pctx, viewer, target, target_name);
                    Ok(())
                });
            }
            14 => {
                abi_support::menu::defer_close_menu(viewer);
                plugin.gui.set_prompt(
                    viewer,
                    ChatPrompt::Charge {
                        target,
                        target_name: target_name.clone(),
                    },
                );
                let msg = plugin.messages.read().text(
                    "pay.prompt.enter_amount_charge",
                    &[("player", &target_name), ("cancel", "cancel")],
                );
                let _ = Player::new(viewer).send(msg);
            }
            16 => {
                let bal = plugin
                    .ledger
                    .format_amount(plugin.ledger.balance_micros(target, "").unwrap_or(0));
                let msg = plugin
                    .messages
                    .read()
                    .text("pay.view.balance", &[("player", &target_name), ("amount", &bal)]);
                let _ = Player::new(viewer).send(msg);
            }
            22 => defer_pay_main(0),
            26 => defer_loan_main(),
            _ => {}
        },
        GuiScreen::PayQuick {
            target,
            target_name,
        } => {
            if slot == 22 {
                defer_pay_player(target, target_name);
            } else if slot == 26 {
                abi_support::menu::defer_close_menu(viewer);
                plugin.gui.set_prompt(
                    viewer,
                    ChatPrompt::Pay {
                        target,
                        target_name: target_name.clone(),
                    },
                );
                let msg = plugin.messages.read().text(
                    "pay.prompt.enter_amount_pay",
                    &[("player", &target_name), ("cancel", "cancel")],
                );
                let _ = Player::new(viewer).send(msg);
            } else if slot >= 10 && slot < 10 + QUICK_PAY_AMOUNTS.len() as u32 {
                let amt = QUICK_PAY_AMOUNTS[(slot - 10) as usize];
                abi_support::menu::defer_close_menu(viewer);
                execute_direct_pay(plugin, viewer, target, &target_name, (amt as i128) * 10_000);
            }
        }
        GuiScreen::VaultMain => match slot {
            10 => defer_pay_main(0),
            12 => defer_loan_main(),
            13 => {
                abi_support::menu::defer_close_menu(viewer);
                let (lang, sym, min_pay, max_pay, loans_on) = {
                    let c = plugin.config.read();
                    (
                        c.language.clone(),
                        c.currency.symbol.clone(),
                        c.pay_limits.min,
                        c.pay_limits.max,
                        c.loans.enabled,
                    )
                };
                let _ = Player::new(viewer).send(Text::legacy(&format!(
                    "&e[VaultCore] &7lang=&f{lang} &7currency=&f{sym} &7pay=&f{min_pay}..{max_pay} &7loans=&f{loans_on} &7(edit Vault/config.yml + /vc reload)"
                )));
            }
            14 => {
                abi_support::menu::defer_close_menu(viewer);
                if Player::new(viewer).has_permission("vaultcore.admin").unwrap_or(false) {
                    let lang = plugin.reload_config();
                    let msg = plugin
                        .messages
                        .read()
                        .text("plugin.reloaded", &[("lang", &lang)]);
                    let _ = Player::new(viewer).send(msg);
                } else {
                    let msg = plugin.messages.read().text("cmd.vault.no_permission", &[]);
                    let _ = Player::new(viewer).send(msg);
                }
            }
            16 => {
                abi_support::menu::defer_close_menu(viewer);
                let _ = Player::new(viewer).send(Text::legacy(&format!(
                    "&bVaultCore &7{} (native Rust) — up to date.",
                    env!("CARGO_PKG_VERSION")
                )));
            }
            _ => {}
        },
        GuiScreen::LoanMain => match slot {
            11 => {
                abi_support::menu::defer_close_menu(viewer);
                plugin.gui.set_prompt(viewer, ChatPrompt::LoanRequest);
                let msg = plugin
                    .messages
                    .read()
                    .text("loan.prompt.amount", &[("cancel", "cancel")]);
                let _ = Player::new(viewer).send(msg);
            }
            13 => {
                abi_support::menu::defer_close_menu(viewer);
                send_loan_status(plugin, viewer);
            }
            15 => {
                abi_support::menu::defer_close_menu(viewer);
                match plugin.loans.active_loan(viewer) {
                    Ok(Some(loan)) => {
                        plugin.gui.set_prompt(viewer, ChatPrompt::LoanRepay);
                        let rem = format_raw_micros(loan.remaining_micros);
                        let msg = plugin
                            .messages
                            .read()
                            .text("loan.prompt.pay_amount", &[("remaining", &rem), ("cancel", "cancel")]);
                        let _ = Player::new(viewer).send(msg);
                    }
                    _ => {
                        let msg = plugin.messages.read().text("loan.none", &[]);
                        let _ = Player::new(viewer).send(msg);
                    }
                }
            }
            22 => defer_pay_main(0),
            _ => {}
        },
    }
    Ok(())
}

/// Handles `INVENTORY_CLOSE` guarding against `REPLACED` menu races.
pub fn handle_inventory_close(plugin: &VaultCore, ev: &event::MenuEvent<'_>) {
    plugin
        .gui
        .menus
        .close_if_container(ev.player(), ev.container());
}

/// Handles `PLAYER_CHAT` when a player has an active GUI amount prompt.
pub fn handle_chat_prompt(plugin: &VaultCore, ev: &mut event::PlayerTextEvent<'_>) {
    let player = ev.player();
    let Some(prompt) = plugin.gui.take_prompt(player) else {
        return;
    };
    ev.cancel();
    let text = ev.text().trim();
    if plugin.messages.read().is_cancel_word(text) {
        let key = match prompt {
            ChatPrompt::LoanRequest | ChatPrompt::LoanRepay => "loan.cancelled",
            _ => "pay.cancelled",
        };
        let msg = plugin.messages.read().text(key, &[]);
        let _ = Player::new(player).send(msg);
        return;
    }

    match prompt {
        ChatPrompt::Pay {
            target,
            target_name,
        } => match parse_amount_micros(text) {
            Ok(amount) if amount > 0 => {
                execute_direct_pay(plugin, player, target, &target_name, amount);
            }
            _ => {
                let msg = plugin.messages.read().text("pay.invalid_amount", &[]);
                let _ = Player::new(player).send(msg);
            }
        },
        ChatPrompt::Charge {
            target,
            target_name,
        } => match parse_amount_micros(text) {
            Ok(amount) if amount > 0 => {
                execute_charge(plugin, player, target, &target_name, amount);
            }
            _ => {
                let msg = plugin.messages.read().text("pay.invalid_amount", &[]);
                let _ = Player::new(player).send(msg);
            }
        },
        ChatPrompt::LoanRequest => match parse_amount_micros(text) {
            Ok(amount) if amount > 0 => {
                let pname = Player::new(player)
                    .name()
                    .ok()
                    .or_else(|| plugin.ledger.name_of(player))
                    .unwrap_or_else(|| "Player".to_owned());
                let max_inst = plugin.config.read().loans.max_installments.clamp(1, 10);
                match plugin
                    .loans
                    .create_loan(player, &pname, amount, max_inst, None)
                {
                    Ok(loan) => {
                        let amt = plugin.ledger.format_amount(loan.principal_micros);
                        let inst_amt = plugin.ledger.format_amount(loan.installment_micros);
                        let hours = (loan.interval_seconds / 3600).to_string();
                        let msg = plugin.messages.read().text(
                            "loan.created",
                            &[
                                ("amount", &amt),
                                ("installments", &max_inst.to_string()),
                                ("installment_amount", &inst_amt),
                                ("interval_hours", &hours),
                            ],
                        );
                        let _ = Player::new(player).send(msg);
                    }
                    Err(e) => {
                        let _ = Player::new(player).send(Text::legacy(&format!("&c{e}")));
                    }
                }
            }
            _ => {
                let msg = plugin
                    .messages
                    .read()
                    .text("loan.error.invalid_number", &[]);
                let _ = Player::new(player).send(msg);
            }
        },
        ChatPrompt::LoanRepay => {
            let is_all = text.eq_ignore_ascii_case("all") || text.eq_ignore_ascii_case("todo");
            let parsed = if is_all {
                Ok(0)
            } else {
                parse_amount_micros(text)
            };
            match parsed {
                Ok(amount) => match plugin.loans.repay_loan(player, amount, is_all) {
                    Ok((paid, rem, _)) => {
                        let p_str = plugin.ledger.format_amount(paid);
                        let r_str = plugin.ledger.format_amount(rem);
                        let msg = if rem == 0 {
                            plugin.messages.read().text("loan.paid", &[])
                        } else {
                            plugin.messages.read().text(
                                "loan.pay.success",
                                &[("amount", &p_str), ("remaining", &r_str)],
                            )
                        };
                        let _ = Player::new(player).send(msg);
                    }
                    Err(e) => {
                        let _ = Player::new(player).send(Text::legacy(&format!("&c{e}")));
                    }
                },
                Err(_) => {
                    let msg = plugin
                        .messages
                        .read()
                        .text("loan.error.invalid_number", &[]);
                    let _ = Player::new(player).send(msg);
                }
            }
        }
    }
}

/// Executes a limit-checked atomic player-to-player payment.
pub fn execute_direct_pay(
    plugin: &VaultCore,
    sender: Uuid,
    target: Uuid,
    target_name: &str,
    amount_micros: i128,
) {
    let p_sender = Player::new(sender);
    let bypass_min = p_sender
        .has_permission("vaultcore.pay.bypass_min")
        .unwrap_or(false);
    let bypass_max = p_sender
        .has_permission("vaultcore.pay.bypass_max")
        .unwrap_or(false);
    if let Err((key, bound)) = check_pay_limits(&plugin.ledger, amount_micros, bypass_min, bypass_max)
    {
        let msg = plugin
            .messages
            .read()
            .text(&key, &[("min", &bound), ("max", &bound)]);
        let _ = p_sender.send(msg);
        return;
    }

    let sender_name = p_sender
        .name()
        .ok()
        .or_else(|| plugin.ledger.name_of(sender))
        .unwrap_or_else(|| "Player".to_owned());
    let _ = plugin.ledger.create_account(sender, &sender_name, "");
    let _ = plugin.ledger.create_account(target, target_name, "");

    let tax_cfg = plugin.ledger.config().read().pay_tax.clone();
    let tax_exempt = !tax_cfg.exempt_permission.is_empty()
        && p_sender
            .has_permission(&tax_cfg.exempt_permission)
            .unwrap_or(false);

    match plugin.ledger.transfer_with_tax_micros(
        sender,
        target,
        "",
        amount_micros,
        &tax_cfg,
        tax_exempt,
        "cmd:pay",
    ) {
        Ok((_, _, fee_micros)) => {
            let net_micros = amount_micros.saturating_sub(fee_micros);
            let formatted = plugin.ledger.format_amount(amount_micros);
            let s_msg = plugin
                .messages
                .read()
                .text("pay.sent_ok", &[("amount", &formatted), ("player", target_name)]);
            let _ = p_sender.send(s_msg);
            if fee_micros > 0 {
                let fee_fmt = plugin.ledger.format_amount(fee_micros);
                let net_fmt = plugin.ledger.format_amount(net_micros);
                let _ = p_sender.send(Text::legacy(&format!(
                    "§7  (Tax: §c-{fee_fmt}§7 | Recipient receives: §a{net_fmt}§7)"
                )));
                let r_msg = plugin.messages.read().text(
                    "pay.received_ok",
                    &[("amount", &net_fmt), ("player", &sender_name)],
                );
                let _ = Player::new(target).send(r_msg);
            } else {
                let r_msg = plugin.messages.read().text(
                    "pay.received_ok",
                    &[("amount", &formatted), ("player", &sender_name)],
                );
                let _ = Player::new(target).send(r_msg);
            }
        }
        Err(LedgerError::InsufficientFunds | LedgerError::NoAccount) => {
            let msg = plugin.messages.read().text("pay.not_enough_money", &[]);
            let _ = p_sender.send(msg);
        }
        Err(_) => {
            let msg = plugin.messages.read().text("pay.withdraw_failed", &[]);
            let _ = p_sender.send(msg);
        }
    }
}

/// Sends a payment request (charge) immediately if target is online, or queues it in SQLite.
pub fn execute_charge(
    plugin: &VaultCore,
    requester: Uuid,
    target: Uuid,
    target_name: &str,
    amount_micros: i128,
) {
    let p_req = Player::new(requester);
    let bypass_min = p_req.has_permission("vaultcore.pay.bypass_min").unwrap_or(false);
    let bypass_max = p_req.has_permission("vaultcore.pay.bypass_max").unwrap_or(false);
    if let Err((key, bound)) = check_pay_limits(&plugin.ledger, amount_micros, bypass_min, bypass_max)
    {
        let msg = plugin
            .messages
            .read()
            .text(&key, &[("min", &bound), ("max", &bound)]);
        let _ = p_req.send(msg);
        return;
    }

    let req_name = p_req
        .name()
        .ok()
        .or_else(|| plugin.ledger.name_of(requester))
        .unwrap_or_else(|| "Player".to_owned());
    let formatted = plugin.ledger.format_amount(amount_micros);
    let raw_amt = format_raw_micros(amount_micros);

    let is_online = Player::online()
        .unwrap_or_default()
        .into_iter()
        .any(|p| p.uuid().to_u128() == target.to_u128());
    if is_online {
        let json = format!(
            r#"{{"text":"[Pay] ","color":"gold","extra":[{{"text":"{} requests {} — click to pay","color":"yellow","click_event":{{"action":"run_command","command":"/pay {} {}"}}}}]}}"#,
            escape_json(&req_name),
            escape_json(&formatted),
            escape_json(&req_name),
            escape_json(&raw_amt)
        );
        let _ = Player::new(target).send(Text::json(json));
        let msg = plugin.messages.read().text(
            "pay.request.sent",
            &[("player", target_name), ("amount_formatted", &formatted)],
        );
        let _ = p_req.send(msg);
    } else if queue_offline_charge(
        &plugin.ledger,
        target,
        target_name,
        requester,
        &req_name,
        amount_micros,
        "",
    )
    .is_ok()
    {
        let msg = plugin.messages.read().text(
            "pay.request.stored",
            &[("player", target_name), ("amount_formatted", &formatted)],
        );
        let _ = p_req.send(msg);
    }
}

/// Sends a player's active loan status message.
pub fn send_loan_status(plugin: &VaultCore, player: Uuid) {
    let p = Player::new(player);
    match plugin.loans.active_loan(player) {
        Ok(Some(loan)) => {
            let now = chrono::Utc::now().timestamp();
            let mins_left = ((loan.next_charge_at - now).max(0) / 60).to_string();
            let inst_left = if loan.installment_micros > 0 {
                (loan.remaining_micros + loan.installment_micros - 1) / loan.installment_micros
            } else {
                0
            };
            let pr = plugin.ledger.format_amount(loan.principal_micros);
            let rem = plugin.ledger.format_amount(loan.remaining_micros);
            let inst = plugin.ledger.format_amount(loan.installment_micros);
            let msg = plugin.messages.read().text(
                "loan.status",
                &[
                    ("principal", &pr),
                    ("remaining", &rem),
                    ("installment", &inst),
                    ("installments_left", &inst_left.to_string()),
                    ("next_in_minutes", &mins_left),
                ],
            );
            let _ = p.send(msg);
        }
        _ => {
            let msg = plugin.messages.read().text("loan.none", &[]);
            let _ = p.send(msg);
        }
    }
}

/// Delivers up to `pay_pending.max_on_join` stored charge requests on player join.
pub fn deliver_pending_charges(plugin: &VaultCore, player: Uuid) {
    let Ok((charges, total)) = drain_charges_on_join(&plugin.ledger, player) else {
        return;
    };
    if charges.is_empty() {
        return;
    }
    let p = Player::new(player);
    let hdr = plugin
        .messages
        .read()
        .text("pay.pending.header", &[("count", &total.to_string())]);
    let _ = p.send(hdr);
    for ch in &charges {
        let formatted = plugin.ledger.format_amount(ch.amount_micros);
        let raw_amt = format_raw_micros(ch.amount_micros);
        let json = format!(
            r#"{{"text":"- ","color":"gray","extra":[{{"text":"{} requests {} (click to pay)","color":"yellow","click_event":{{"action":"run_command","command":"/pay {} {}"}}}}]}}"#,
            escape_json(&ch.requester_name),
            escape_json(&formatted),
            escape_json(&ch.requester_name),
            escape_json(&raw_amt)
        );
        let _ = p.send(Text::json(json));
    }
    if total > charges.len() {
        let notice = plugin.messages.read().text(
            "pay.pending.limit_notice",
            &[
                ("shown", &charges.len().to_string()),
                ("total", &total.to_string()),
            ],
        );
        let _ = p.send(notice);
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if u32::from(c) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

/// Formats a player-head lore line safely without leaving raw PAPI tags.
fn balance_lore(bal: &str) -> Text {
    Text::legacy(&format!("&7Balance: &6{bal}"))
}
