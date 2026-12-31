//! Interactive Chest GUIs powered by `abi_support::menu::OpenMenuTracker`.
//!
//! Views:
//! 1. **Main Economy Dashboard** (27 slots): player balance summary, Top Balances shortcut,
//!    Transaction History shortcut, Quick Admin Manage shortcut (if `economygui.admin`), Close.
//! 2. **Paginated Top Balances Leaderboard** (54 slots): player heads sorted richest-first.
//! 3. **Paginated Transaction History** (54 slots): `economy_transactions` entries with `+/-`
//!    color coding, timestamp, executor, and description.
//! 4. **Manage Player Balance** (54 slots, admin only): preset give/take/set buttons plus a
//!    custom chat-prompt button for arbitrary amounts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use chrono::Utc;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Player, Profile, Uuid, event, raw,
};
use uuid::Uuid as StdUuid;

use crate::config::LoadedBundle;
use crate::economy::{
    BalanceAction, OpOutcome, apply_balance_action, collect_top_balances, get_balance,
    to_abi_uuid, to_std_uuid,
};
use crate::storage::TransactionStorage;
use crate::text::{
    format_money, format_relative_time, format_signed_money, format_timestamp_ms, parse_amount,
    to_text,
};

/// Permission nodes registered by `econgui`.
pub const PERM_USE: &str = "economygui.use";
/// Permission node for Top Balances GUI/command.
pub const PERM_TOP: &str = "economygui.top";
/// Permission node for viewing own transaction history.
pub const PERM_HISTORY: &str = "economygui.history";
/// Permission node for viewing other players' transaction history.
pub const PERM_HISTORY_OTHERS: &str = "economygui.history.others";
/// Permission node for admin balance management GUI/commands.
pub const PERM_ADMIN: &str = "economygui.admin";
/// Permission node for reloading config and language files.
pub const PERM_RELOAD: &str = "economygui.reload";

/// Content slots used by paginated 54-slot views (4 rows of 7 centered items = 28 per page).
pub const PAGE_CONTENT_SLOTS: &[u32] = &[
    10, 11, 12, 13, 14, 15, 16,
    19, 20, 21, 22, 23, 24, 25,
    28, 29, 30, 31, 32, 33, 34,
    37, 38, 39, 40, 41, 42, 43,
];

/// Active GUI view kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// Main Economy Dashboard (9x3).
    Dashboard,
    /// Paginated Top Balances Leaderboard (9x6).
    TopBalances,
    /// Paginated Transaction History (9x6).
    History,
    /// Admin Manage Player Balance (9x6).
    ManagePlayer,
}

/// Slot action bound to a clickable GUI item.
#[derive(Clone, Debug)]
pub enum SlotAction {
    /// Return to Main Dashboard.
    OpenDashboard,
    /// Open Top Balances leaderboard at page.
    OpenTop(usize),
    /// Open Transaction History for a player at page.
    OpenHistory {
        /// Target player UUID.
        target: Uuid,
        /// Target player username.
        target_name: String,
        /// 0-based page index.
        page: usize,
    },
    /// Open Manage Player Balance menu for a player (admin only).
    OpenManage {
        /// Target player UUID.
        target: Uuid,
        /// Target player username.
        target_name: String,
    },
    /// Apply a preset balance adjustment immediately.
    ApplyPreset {
        /// Target player UUID.
        target: Uuid,
        /// Target player username.
        target_name: String,
        /// Give / Take / Set action.
        action: BalanceAction,
        /// Amount to apply.
        amount: f64,
    },
    /// Close GUI and prompt viewer in chat for a custom amount.
    PromptCustom {
        /// Target player UUID.
        target: Uuid,
        /// Target player username.
        target_name: String,
        /// Give / Take / Set action.
        action: BalanceAction,
    },
    /// Close the menu.
    Close,
}

/// Per-player open GUI session state tracked by [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct EconMenuSession {
    /// Current view kind.
    pub kind: MenuKind,
    /// Total inventory size (`rows * 9`).
    pub menu_size: u32,
    /// Slot -> action map.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Pending chat-prompt state when an admin clicks Custom Amount in the Manage GUI.
#[derive(Clone, Debug)]
pub struct PendingPrompt {
    /// Target player UUID.
    pub target: Uuid,
    /// Target player username.
    pub target_name: String,
    /// Action to perform once the admin sends a number in chat.
    pub action: BalanceAction,
}

/// Shared concurrent runtime state owned by [`crate::EconGui`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/econgui`).
    pub data_dir: PathBuf,
    /// Hot-reloadable config & language bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent `economy_transactions` SQLite WAL storage.
    pub storage: Arc<TransactionStorage>,
    /// Tracked open GUI sessions.
    pub sessions: OpenMenuTracker<EconMenuSession>,
    /// Active custom-amount chat prompts keyed by admin UUID.
    pub pending_prompts: RwLock<HashMap<StdUuid, PendingPrompt>>,
}

impl RuntimeState {
    /// Returns a snapshot of the currently loaded [`LoadedBundle`].
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml` and `lang/messages_<lang>.yml`.
    pub fn reload(&self) -> crate::error::EconGuiResult<Arc<LoadedBundle>> {
        let config_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&self.data_dir, &config_dir)?);
        *self.bundle.write() = Arc::clone(&fresh);
        Ok(fresh)
    }
}

/// Pure pagination helper returning `(clamped_page, total_pages, offset)`.
#[must_use]
pub fn paginate_total(total_items: usize, page: usize, per_page: usize) -> (usize, usize, usize) {
    let per = per_page.max(1);
    let total_pages = total_items.div_ceil(per).max(1);
    let clamped = page.min(total_pages - 1);
    (clamped, total_pages, clamped * per)
}

fn has_perm(player: Uuid, node: &str) -> bool {
    raw::commands::has_permission(player, node).unwrap_or(false)
}

fn make_item(
    item_id: &str,
    display: &str,
    lore: &[String],
    profile: Option<&Profile>,
    glow: bool,
) -> Option<ItemStack> {
    let stack = ItemStack::of(item_id, 1)
        .or_else(|_| ItemStack::of("minecraft:paper", 1))
        .ok()?;
    let mut meta = ItemMeta::new();
    if let Some(p) = profile {
        meta = meta.profile(p);
    }
    if !display.is_empty() {
        meta = meta.name(to_text(display));
    }
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    if glow {
        meta = meta.glint(true);
    }
    for (k, v) in meta.components() {
        let _ = stack.set_component(&k, &v);
    }
    Some(stack)
}

fn fill_border(menu: Menu, rows: u32, material: &str) -> Menu {
    let size = rows * 9;
    let Some(proto) = make_item(material, " ", &[], None, false) else {
        return menu;
    };
    let mut m = menu;
    for slot in 0..size {
        let r = slot / 9;
        let c = slot % 9;
        if (r == 0 || r == rows - 1 || c == 0 || c == 8)
            && let Ok(copy) = proto.try_clone()
        {
            m = m.set(slot, copy);
        }
    }
    m
}

/// Opens the Main Economy Dashboard (9x3) for `viewer`.
pub fn open_dashboard_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, viewer: Uuid) -> Result<()> {
    let bundle = state.bundle();
    let viewer_name = Player::new(viewer).name().unwrap_or_else(|_| "Player".to_owned());
    let bal = get_balance(viewer).unwrap_or(0.0);
    let tx_count = state.storage.count_history_for(to_std_uuid(viewer)).unwrap_or(0);
    let is_admin = has_perm(viewer, PERM_ADMIN);

    let title = bundle.messages.get("gui.title", "Economy Management");
    let rows = 3u32;
    let mut menu = fill_border(
        Menu::chest(rows, to_text(&format!("&6&l{title}"))),
        rows,
        "minecraft:gray_stained_glass_pane",
    );
    let mut slot_actions = HashMap::new();

    // Slot 10: Player Balance Info
    let head_profile = Profile::named(&viewer_name);
    if let Some(item) = make_item(
        "minecraft:player_head",
        &format!("&e&l{viewer_name}"),
        &[
            format!("&7Balance: &a${}", format_money(bal)),
            format!("&7Transactions: &f{tx_count}"),
        ],
        Some(&head_profile),
        false,
    ) {
        menu = menu.set(10, item);
    }

    // Slot 12: Top Balances Leaderboard
    if let Some(item) = make_item(
        "minecraft:gold_ingot",
        "&6&lTop Balances",
        &[
            "&7View the richest players on the server.".to_owned(),
            "&eClick to open leaderboard.".to_owned(),
        ],
        None,
        true,
    ) {
        menu = menu.set(12, item);
        slot_actions.insert(12, SlotAction::OpenTop(0));
    }

    // Slot 14: Transaction History
    let hist_title = bundle.messages.get("gui.history", "Operations History");
    if let Some(item) = make_item(
        "minecraft:book",
        &format!("&b&l{hist_title}"),
        &[
            format!("&7Your logged entries: &f{tx_count}"),
            "&eClick to view history.".to_owned(),
        ],
        None,
        false,
    ) {
        menu = menu.set(14, item);
        slot_actions.insert(
            14,
            SlotAction::OpenHistory {
                target: viewer,
                target_name: viewer_name.clone(),
                page: 0,
            },
        );
    }

    // Slot 16: Admin Manage Self (or tip to use /egui manage <player>)
    if is_admin {
        if let Some(item) = make_item(
            "minecraft:emerald",
            "&a&lManage Balances (Admin)",
            &[
                "&7Click to manage your balance,".to_owned(),
                "&7or click a player in &eTop Balances&7.".to_owned(),
                "&7Command: &f/egui manage <player>".to_owned(),
            ],
            None,
            false,
        ) {
            menu = menu.set(16, item);
            slot_actions.insert(
                16,
                SlotAction::OpenManage {
                    target: viewer,
                    target_name: viewer_name,
                },
            );
        }
    } else if let Some(item) = make_item(
        "minecraft:paper",
        "&7Economy Stats",
        &[
            format!(
                "&7Total server logs: &f{}",
                state.storage.transaction_count()
            ),
        ],
        None,
        false,
    ) {
        menu = menu.set(16, item);
    }

    // Slot 22: Close button
    let close_label = bundle.messages.get("gui.close", "Close");
    if let Some(item) = make_item("minecraft:barrier", &format!("&c{close_label}"), &[], None, false)
    {
        menu = menu.set(22, item);
        slot_actions.insert(22, SlotAction::Close);
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "econgui_dashboard",
        "minecraft:generic_9x3",
        EconMenuSession {
            kind: MenuKind::Dashboard,
            menu_size: rows * 9,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the paginated Top Balances Leaderboard GUI (9x6).
pub fn open_top_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let entries = collect_top_balances(&state.storage);
    let per_page = PAGE_CONTENT_SLOTS.len();
    let (clamped, total_pages, offset) = paginate_total(entries.len(), page, per_page);
    let slice = &entries[offset..(offset + per_page).min(entries.len())];
    let is_admin = has_perm(viewer, PERM_ADMIN);

    let rows = 6u32;
    let mut menu = fill_border(
        Menu::chest(
            rows,
            to_text(&format!(
                "&6&lTop Balances &7({}/{})",
                clamped + 1,
                total_pages
            )),
        ),
        rows,
        "minecraft:black_stained_glass_pane",
    );
    let mut slot_actions = HashMap::new();

    if slice.is_empty() {
        let empty = bundle.messages.get("gui.no-players", "No players found");
        if let Some(item) = make_item("minecraft:barrier", &format!("&c{empty}"), &[], None, false)
        {
            menu = menu.set(22, item);
        }
    } else {
        for (idx, (&slot, &(std_u, ref name, bal))) in
            PAGE_CONTENT_SLOTS.iter().zip(slice.iter()).enumerate()
        {
            let rank = offset + idx + 1;
            let mut lore = vec![format!("&7Balance: &a${}", format_money(bal))];
            if is_admin {
                lore.push("&eClick to manage player balance.".to_owned());
            } else if has_perm(viewer, PERM_HISTORY_OTHERS) {
                lore.push("&eClick to view transaction history.".to_owned());
            }
            let prof = Profile::named(name);
            let rank_color = match rank {
                1 => "&6",
                2 => "&f",
                3 => "&c",
                _ => "&e",
            };
            if let Some(item) = make_item(
                "minecraft:player_head",
                &format!("{rank_color}#{rank} &f{name}"),
                &lore,
                Some(&prof),
                rank <= 3,
            ) {
                menu = menu.set(slot, item);
                let target = to_abi_uuid(std_u);
                if is_admin {
                    slot_actions.insert(
                        slot,
                        SlotAction::OpenManage {
                            target,
                            target_name: name.clone(),
                        },
                    );
                } else if has_perm(viewer, PERM_HISTORY_OTHERS) {
                    slot_actions.insert(
                        slot,
                        SlotAction::OpenHistory {
                            target,
                            target_name: name.clone(),
                            page: 0,
                        },
                    );
                }
            }
        }
    }

    menu = add_pagination_bar(
        menu,
        &mut slot_actions,
        &bundle,
        clamped,
        total_pages,
        SlotAction::OpenTop,
    );

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "econgui_top",
        "minecraft:generic_9x6",
        EconMenuSession {
            kind: MenuKind::TopBalances,
            menu_size: rows * 9,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the paginated Transaction History GUI (9x6) for `target`.
pub fn open_history_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let target_std = to_std_uuid(target);
    let total = state.storage.count_history_for(target_std).unwrap_or(0);
    let per_page = PAGE_CONTENT_SLOTS.len();
    let (clamped, total_pages, offset) = paginate_total(total, page, per_page);
    let records = state
        .storage
        .fetch_history_for(target_std, per_page, offset)
        .unwrap_or_default();
    let now_ms = Utc::now().timestamp_millis();

    let rows = 6u32;
    let mut menu = fill_border(
        Menu::chest(
            rows,
            to_text(&format!(
                "&b&lHistory: &f{target_name} &7({}/{})",
                clamped + 1,
                total_pages
            )),
        ),
        rows,
        "minecraft:blue_stained_glass_pane",
    );
    let mut slot_actions = HashMap::new();

    if records.is_empty() {
        let empty = bundle
            .messages
            .get("messages.history_empty", "&cThis player has no transaction history.");
        if let Some(item) = make_item("minecraft:paper", empty, &[], None, false) {
            menu = menu.set(22, item);
        }
    } else {
        for (&slot, rec) in PAGE_CONTENT_SLOTS.iter().zip(records.iter()) {
            let (item_id, color) = if rec.amount > 0.0 {
                ("minecraft:lime_dye", "&a")
            } else if rec.amount < 0.0 {
                ("minecraft:red_dye", "&c")
            } else {
                ("minecraft:gray_dye", "&7")
            };
            let title = format!("{color}{}", format_signed_money(rec.amount));
            let desc = rec.description.as_deref().unwrap_or("No description");
            let exec = rec.executor.as_deref().unwrap_or("SYSTEM");
            let lore = vec![
                format!("&7ID: &f#{}", rec.id),
                format!("&7Desc: &f{desc}"),
                format!("&7By: &e{exec}"),
                format!(
                    "&7Date: &f{} &8({})",
                    format_timestamp_ms(rec.timestamp),
                    format_relative_time(rec.timestamp, now_ms)
                ),
            ];
            if let Some(item) = make_item(item_id, &title, &lore, None, false) {
                menu = menu.set(slot, item);
            }
        }
    }

    let t_name = target_name.clone();
    menu = add_pagination_bar(
        menu,
        &mut slot_actions,
        &bundle,
        clamped,
        total_pages,
        move |p| SlotAction::OpenHistory {
            target,
            target_name: t_name.clone(),
            page: p,
        },
    );

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "econgui_history",
        "minecraft:generic_9x6",
        EconMenuSession {
            kind: MenuKind::History,
            menu_size: rows * 9,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the admin Manage Player Balance GUI (9x6).
pub fn open_manage_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target: Uuid,
    target_name: String,
) -> Result<()> {
    let bundle = state.bundle();
    let bal = get_balance(target).unwrap_or(0.0);
    let rows = 6u32;
    let title = bundle.messages.format(
        "gui.player-menu-prefix",
        "Player Menu: %player%",
        &[("%player%", &target_name)],
    );
    let mut menu = fill_border(
        Menu::chest(rows, to_text(&format!("&2&l{title}"))),
        rows,
        "minecraft:black_stained_glass_pane",
    );
    let mut slot_actions = HashMap::new();

    // Slot 13: Target Player Summary Head
    let prof = Profile::named(&target_name);
    if let Some(item) = make_item(
        "minecraft:player_head",
        &format!("&e&l{target_name}"),
        &[
            format!("&7Balance: &a${}", format_money(bal)),
            "&7Choose a preset or custom amount below.".to_owned(),
        ],
        Some(&prof),
        false,
    ) {
        menu = menu.set(13, item);
    }

    // Row 2: Give presets (19, 20, 21) and Take presets (23, 24, 25)
    let give_presets = [(19u32, 100.0), (20u32, 1000.0), (21u32, 10_000.0)];
    for (slot, amt) in give_presets {
        if let Some(item) = make_item(
            "minecraft:lime_concrete",
            &format!("&a+ ${}", format_money(amt)),
            &[format!("&7Click to give &a${}&7.", format_money(amt))],
            None,
            false,
        ) {
            menu = menu.set(slot, item);
            slot_actions.insert(
                slot,
                SlotAction::ApplyPreset {
                    target,
                    target_name: target_name.clone(),
                    action: BalanceAction::Give,
                    amount: amt,
                },
            );
        }
    }

    let take_presets = [(23u32, 100.0), (24u32, 1000.0), (25u32, 10_000.0)];
    for (slot, amt) in take_presets {
        if let Some(item) = make_item(
            "minecraft:red_concrete",
            &format!("&c- ${}", format_money(amt)),
            &[format!("&7Click to take &c${}&7.", format_money(amt))],
            None,
            false,
        ) {
            menu = menu.set(slot, item);
            slot_actions.insert(
                slot,
                SlotAction::ApplyPreset {
                    target,
                    target_name: target_name.clone(),
                    action: BalanceAction::Take,
                    amount: amt,
                },
            );
        }
    }

    // Row 3: Custom chat prompts (29 Give, 31 Set, 33 Take)
    let custom_buttons = [
        (29u32, "minecraft:emerald_block", "&aCustom Give", BalanceAction::Give),
        (31u32, "minecraft:gold_block", "&eCustom Set", BalanceAction::Set),
        (33u32, "minecraft:redstone_block", "&cCustom Take", BalanceAction::Take),
    ];
    for (slot, mat, label, action) in custom_buttons {
        if let Some(item) = make_item(
            mat,
            label,
            &["&7Click to enter a custom amount in chat.".to_owned()],
            None,
            true,
        ) {
            menu = menu.set(slot, item);
            slot_actions.insert(
                slot,
                SlotAction::PromptCustom {
                    target,
                    target_name: target_name.clone(),
                    action,
                },
            );
        }
    }

    // Row 4: Set presets (39 = $5000, 41 = Reset $0) + History shortcut (40)
    if let Some(item) = make_item(
        "minecraft:yellow_concrete",
        "&eSet $5,000",
        &["&7Set balance directly to &e$5,000&7.".to_owned()],
        None,
        false,
    ) {
        menu = menu.set(39, item);
        slot_actions.insert(
            39,
            SlotAction::ApplyPreset {
                target,
                target_name: target_name.clone(),
                action: BalanceAction::Set,
                amount: 5000.0,
            },
        );
    }
    if let Some(item) = make_item(
        "minecraft:book",
        "&bView History",
        &[format!("&7Inspect transactions for &f{target_name}&7.")],
        None,
        false,
    ) {
        menu = menu.set(40, item);
        slot_actions.insert(
            40,
            SlotAction::OpenHistory {
                target,
                target_name: target_name.clone(),
                page: 0,
            },
        );
    }
    if let Some(item) = make_item(
        "minecraft:orange_concrete",
        "&6Reset to $0",
        &["&cSets balance to $0.".to_owned()],
        None,
        false,
    ) {
        menu = menu.set(41, item);
        slot_actions.insert(
            41,
            SlotAction::ApplyPreset {
                target,
                target_name: target_name.clone(),
                action: BalanceAction::Set,
                amount: 0.0,
            },
        );
    }

    // Bottom navigation: Back (45), Close (49)
    if let Some(item) = make_item("minecraft:arrow", "&eBack", &[], None, false) {
        menu = menu.set(45, item);
        slot_actions.insert(45, SlotAction::OpenDashboard);
    }
    if let Some(item) = make_item("minecraft:barrier", "&cClose", &[], None, false) {
        menu = menu.set(49, item);
        slot_actions.insert(49, SlotAction::Close);
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "econgui_manage",
        "minecraft:generic_9x6",
        EconMenuSession {
            kind: MenuKind::ManagePlayer,
            menu_size: rows * 9,
            slot_actions,
        },
    );
    Ok(())
}

fn add_pagination_bar<F>(
    mut menu: Menu,
    slot_actions: &mut HashMap<u32, SlotAction>,
    bundle: &LoadedBundle,
    page: usize,
    total_pages: usize,
    make_page_action: F,
) -> Menu
where
    F: Fn(usize) -> SlotAction,
{
    if page > 0 {
        let label = bundle.messages.get("gui.previous-page", "Previous Page");
        if let Some(item) = make_item("minecraft:arrow", &format!("&e{label}"), &[], None, false) {
            menu = menu.set(45, item);
            slot_actions.insert(45, make_page_action(page - 1));
        }
    }
    if let Some(item) = make_item("minecraft:compass", "&6Main Menu", &[], None, false) {
        menu = menu.set(48, item);
        slot_actions.insert(48, SlotAction::OpenDashboard);
    }
    let close_label = bundle.messages.get("gui.close", "Close");
    if let Some(item) = make_item("minecraft:barrier", &format!("&c{close_label}"), &[], None, false)
    {
        menu = menu.set(49, item);
        slot_actions.insert(49, SlotAction::Close);
    }
    if page + 1 < total_pages {
        let label = bundle.messages.get("gui.next-page", "Next Page");
        if let Some(item) = make_item("minecraft:arrow", &format!("&e{label}"), &[], None, false) {
            menu = menu.set(53, item);
            slot_actions.insert(53, make_page_action(page + 1));
        }
    }
    menu
}

/// Registers inventory click/drag/close, join/leave, and chat-prompt event handlers.
pub fn register_events(load: &mut Load<crate::EconGui, Concurrent>) -> Result<()> {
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
        LockedSlots::top(session.data.menu_size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let Some(action) = session.data.slot_actions.get(&slot).cloned() else {
            return Ok(());
        };
        handle_slot_click(&plugin.state, ctx, viewer, action);
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if let Some(session) = plugin.state.sessions.get_cloned(viewer)
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.menu_size).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            let _ = plugin
                .state
                .sessions
                .close_if_container(e.player(), e.container());
            Ok(())
        })?;

    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, e| {
        plugin
            .state
            .storage
            .remember_player(to_std_uuid(e.player()), e.name());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.sessions.close(e.player());
        plugin
            .state
            .pending_prompts
            .write()
            .remove(&to_std_uuid(e.player()));
        Ok(())
    })?;

    load.on::<event::PlayerChat>().handle(|plugin, _ctx, e| {
        let viewer = e.player();
        let viewer_std = to_std_uuid(viewer);
        let prompt = plugin.state.pending_prompts.write().remove(&viewer_std);
        let Some(prompt) = prompt else {
            return Ok(());
        };
        e.cancel();
        let bundle = plugin.state.bundle();
        if !has_perm(viewer, PERM_ADMIN) {
            let _ = Player::new(viewer).send(to_text(
                bundle
                    .messages
                    .get("error.no-permission", "You do not have permission."),
            ));
            return Ok(());
        }
        let msg = e.text().trim();
        if msg.eq_ignore_ascii_case("cancel") {
            let _ = Player::new(viewer).send(to_text(
                bundle.messages.get("messages.action-cancelled", "Action cancelled."),
            ));
            return Ok(());
        }
        let Some(amount) = parse_amount(msg) else {
            let _ = Player::new(viewer).send(to_text(
                bundle
                    .messages
                    .get("error.invalid-amount-format", "Invalid amount format."),
            ));
            return Ok(());
        };
        let exec_name = Player::new(viewer).name().unwrap_or_else(|_| "ADMIN".to_owned());
        let outcome = apply_balance_action(
            &bundle,
            &plugin.state.storage,
            prompt.target,
            prompt.action,
            amount,
            &exec_name,
            None,
        );
        send_op_outcome(viewer, &bundle, &prompt.target_name, prompt.action, amount, outcome);
        Ok(())
    })?;

    Ok(())
}

fn handle_slot_click(
    state: &Arc<RuntimeState>,
    _ctx: &Ctx<'_>,
    viewer: Uuid,
    action: SlotAction,
) {
    match action {
        SlotAction::OpenDashboard => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_dashboard_gui(&st, pctx, viewer);
                Ok(())
            });
        }
        SlotAction::OpenTop(page) => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_top_gui(&st, pctx, viewer, page);
                Ok(())
            });
        }
        SlotAction::OpenHistory {
            target,
            target_name,
            page,
        } => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_history_gui(&st, pctx, viewer, target, target_name, page);
                Ok(())
            });
        }
        SlotAction::OpenManage {
            target,
            target_name,
        } => {
            if !has_perm(viewer, PERM_ADMIN) {
                let bundle = state.bundle();
                let _ = Player::new(viewer).send(to_text(
                    bundle
                        .messages
                        .get("error.no-permission", "You don't have permission!"),
                ));
                return;
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_manage_gui(&st, pctx, viewer, target, target_name);
                Ok(())
            });
        }
        SlotAction::ApplyPreset {
            target,
            target_name,
            action,
            amount,
        } => {
            if !has_perm(viewer, PERM_ADMIN) {
                return;
            }
            let bundle = state.bundle();
            let exec_name = Player::new(viewer).name().unwrap_or_else(|_| "ADMIN".to_owned());
            let outcome = apply_balance_action(
                &bundle,
                &state.storage,
                target,
                action,
                amount,
                &exec_name,
                None,
            );
            send_op_outcome(viewer, &bundle, &target_name, action, amount, outcome);
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_manage_gui(&st, pctx, viewer, target, target_name);
                Ok(())
            });
        }
        SlotAction::PromptCustom {
            target,
            target_name,
            action,
        } => {
            if !has_perm(viewer, PERM_ADMIN) {
                return;
            }
            state.pending_prompts.write().insert(
                to_std_uuid(viewer),
                PendingPrompt {
                    target,
                    target_name: target_name.clone(),
                    action,
                },
            );
            state.sessions.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
            let bundle = state.bundle();
            let prompt = bundle.messages.format(
                "messages.enter-amount",
                "Enter amount for %action% (or 'cancel' to abort):",
                &[("%action%", action.label())],
            );
            let _ = Player::new(viewer).send(to_text(&format!("&e{prompt} &7({target_name})")));
        }
        SlotAction::Close => {
            state.sessions.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
    }
}

fn send_op_outcome(
    viewer: Uuid,
    bundle: &LoadedBundle,
    target_name: &str,
    action: BalanceAction,
    amount: f64,
    outcome: OpOutcome,
) {
    let text = match outcome {
        OpOutcome::Ok { new_balance, .. } => format!(
            "&a{} &f${} &afor &e{target_name}&a. New balance: &f${}",
            action.label(),
            format_money(amount),
            format_money(new_balance)
        ),
        OpOutcome::InvalidAmount(msg) => format!("&c{msg}"),
        OpOutcome::ExceedsMax(max) => format!(
            "&c{}",
            bundle.messages.format(
                "error.exceeds-max-amount",
                "Amount exceeds the server limit of $%max_amount%.",
                &[("%max_amount%", &format_money(max))],
            )
        ),
        OpOutcome::InsufficientFunds => format!(
            "&c{}",
            bundle.messages.format(
                "error.insufficient-funds",
                "Insufficient funds for %player%.",
                &[("%player%", target_name)],
            )
        ),
        OpOutcome::Failed(err) => format!("&cAction failed: {err}"),
    };
    let _ = Player::new(viewer).send(to_text(&text));
}
