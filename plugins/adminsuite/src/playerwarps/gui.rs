//! All 9 interactive Chest GUIs (`categories`, `warps`, `my-warps`, `edit-warp`, `favorites`,
//! `recents`, `rate-warp`, `whitelist`, `blacklist`) backed by `abi_support::menu::OpenMenuTracker`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::menu::{OpenMenuTracker, PlayerKey};
use parking_lot::Mutex;
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::event::{ClickEvent, DragEvent, Event as _, MenuEvent, PlayerTextEvent};
use soulshale_plugin::{
    Ctx, ItemMeta, ItemStack, LockedSlots, Menu, Owner, Player, Profile, Result, Uuid, Vec3,
    scheduler,
};

use super::PluginState;
use super::config::{
    GuiItemTemplate, GuiTemplate, PluginConfigBundle, format_text,
};
use super::economy::{self, ChargeOutcome};
use super::model::{
    AccessKind, AccessMode, NameValidationError, WarpAccessEntry, WarpView, format_uuid,
    parse_uuid, resolve_warp_limit, sort_warp_views,
};
use super::teleport;

/// Identifies one of the 9 AxPlayerWarps GUI screens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Screen {
    /// `guis/categories.yml`
    Categories,
    /// `guis/warps.yml`
    Warps {
        /// 0-based page index.
        page: usize,
        /// Optional category id filter.
        category: Option<String>,
        /// Optional search filter (warp name or owner name).
        search: Option<String>,
        /// Index into `config.sort_modes`.
        sort_index: usize,
    },
    /// `guis/my-warps.yml`
    MyWarps {
        /// 0-based page index.
        page: usize,
        /// Optional category id filter.
        category: Option<String>,
        /// Optional search filter.
        search: Option<String>,
        /// Index into `config.sort_modes`.
        sort_index: usize,
    },
    /// `guis/edit-warp.yml`
    EditWarp {
        /// Target warp ID.
        warp_id: i64,
    },
    /// `guis/favorites.yml`
    Favorites {
        /// 0-based page index.
        page: usize,
    },
    /// `guis/recents.yml`
    Recents {
        /// 0-based page index.
        page: usize,
    },
    /// `guis/rate-warp.yml`
    RateWarp {
        /// Target warp ID.
        warp_id: i64,
    },
    /// `guis/whitelist.yml`
    Whitelist {
        /// Target warp ID.
        warp_id: i64,
        /// 0-based page index.
        page: usize,
    },
    /// `guis/blacklist.yml`
    Blacklist {
        /// Target warp ID.
        warp_id: i64,
        /// 0-based page index.
        page: usize,
    },
}

impl Screen {
    /// Canonical GUI id matching `guis/<id>.yml`.
    #[must_use]
    pub const fn menu_id(&self) -> &'static str {
        match self {
            Self::Categories => "categories",
            Self::Warps { .. } => "warps",
            Self::MyWarps { .. } => "my-warps",
            Self::EditWarp { .. } => "edit-warp",
            Self::Favorites { .. } => "favorites",
            Self::Recents { .. } => "recents",
            Self::RateWarp { .. } => "rate-warp",
            Self::Whitelist { .. } => "whitelist",
            Self::Blacklist { .. } => "blacklist",
        }
    }
}

/// Interactive slot binding stored inside an open menu session.
#[derive(Clone, Debug)]
pub enum SlotBinding {
    /// Static or configured button (YAML item key + action list).
    Button {
        /// YAML item key (e.g. `sorting`, `category-shop`, `bank`).
        key: String,
        /// Configured action strings.
        actions: Vec<String>,
    },
    /// Dynamic warp item in a paginated list.
    WarpEntry {
        /// Warp ID.
        warp_id: i64,
    },
    /// Dynamic player entry in whitelist/blacklist GUI.
    AccessEntry {
        /// Warp ID.
        warp_id: i64,
        /// Target player UUID string.
        target_uuid: String,
        /// Target player name.
        target_name: String,
        /// Whitelist or blacklist.
        kind: AccessKind,
    },
}

/// Session state attached to [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GuiSessionData {
    /// Currently displayed screen.
    pub screen: Screen,
    /// Navigation stack for `[BACK]` button.
    pub history: Vec<Screen>,
    /// Total top inventory slots (`rows * 9`).
    pub top_size: u32,
    /// Active slot bindings.
    pub bindings: HashMap<u32, SlotBinding>,
}

/// Pending chat input prompt triggered by a GUI button.
#[derive(Clone, Debug)]
pub enum ChatPrompt {
    /// Search in `warps` or `my-warps`.
    Search {
        /// Return screen to re-open with search applied.
        return_screen: Screen,
        /// Navigation history to restore.
        history: Vec<Screen>,
    },
    /// Rate warp (1-5).
    Rate {
        /// Warp ID.
        warp_id: i64,
        /// Return screen (`RateWarp`).
        return_screen: Screen,
        /// History.
        history: Vec<Screen>,
    },
    /// Rename warp.
    Rename {
        /// Warp ID.
        warp_id: i64,
        /// History.
        history: Vec<Screen>,
    },
    /// Set warp teleport price.
    Price {
        /// Warp ID.
        warp_id: i64,
        /// History.
        history: Vec<Screen>,
    },
    /// Append description line.
    AddDescriptionLine {
        /// Warp ID.
        warp_id: i64,
        /// History.
        history: Vec<Screen>,
    },
    /// Add player to whitelist or blacklist.
    AddAccessPlayer {
        /// Warp ID.
        warp_id: i64,
        /// Whitelist or Blacklist.
        kind: AccessKind,
        /// History.
        history: Vec<Screen>,
    },
    /// Transfer warp ownership.
    TransferOwner {
        /// Warp ID.
        warp_id: i64,
        /// History.
        history: Vec<Screen>,
    },
}

/// Manages open Chest GUI sessions, refresh cooldowns, and chat input prompts.
#[derive(Debug, Default)]
pub struct GuiManager {
    /// Active open plugin menus keyed by player UUID.
    pub sessions: OpenMenuTracker<GuiSessionData>,
    prompts: Mutex<HashMap<PlayerKey, ChatPrompt>>,
    refresh_cooldowns: Mutex<HashMap<PlayerKey, Instant>>,
}

impl GuiManager {
    /// Creates a new GUI manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears session, prompt, and cooldown state for a disconnecting player.
    pub fn clear_player(&self, player: Uuid) {
        let pk = PlayerKey::from(player);
        self.sessions.close(player);
        self.prompts.lock().remove(&pk);
        self.refresh_cooldowns.lock().remove(&pk);
    }

    /// Clears all open sessions on disable.
    pub fn clear_all(&self) {
        self.sessions.clear();
        self.prompts.lock().clear();
        self.refresh_cooldowns.lock().clear();
    }

    fn check_refresh_cooldown(&self, player: Uuid, cooldown_ms: u64) -> bool {
        if cooldown_ms == 0 {
            return true;
        }
        let pk = PlayerKey::from(player);
        let now = Instant::now();
        let mut map = self.refresh_cooldowns.lock();
        if let Some(&until) = map.get(&pk)
            && until > now
        {
            return false;
        }
        map.insert(pk, now + Duration::from_millis(cooldown_ms));
        true
    }
}

/// Opens the default GUI configured in `config.yml` (`categories` or `warps`).
pub fn open_default_gui(state: &Arc<PluginState>, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
    let bundle = state.bundle.read().clone();
    let screen = if bundle.config.default_gui.eq_ignore_ascii_case("warps")
        || bundle.config.categories.is_empty()
    {
        Screen::Warps {
            page: 0,
            category: None,
            search: None,
            sort_index: bundle.config.default_sort_index,
        }
    } else {
        Screen::Categories
    };
    open_screen(state, ctx, player, screen, Vec::new())
}

/// Opens a specific [`Screen`] with the given navigation `history`.
pub fn open_screen(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    screen: Screen,
    history: Vec<Screen>,
) -> Result<()> {
    let bundle = state.bundle.read().clone();
    let player_uuid_str = format_uuid(player);

    let (title_str, rows, menu, bindings) = match &screen {
        Screen::Categories => build_categories_menu(state, &bundle, &player_uuid_str),
        Screen::Warps {
            page,
            category,
            search,
            sort_index,
        } => build_warps_menu(
            state,
            &bundle,
            player,
            &player_uuid_str,
            false,
            *page,
            category.as_deref(),
            search.as_deref(),
            *sort_index,
        ),
        Screen::MyWarps {
            page,
            category,
            search,
            sort_index,
        } => build_warps_menu(
            state,
            &bundle,
            player,
            &player_uuid_str,
            true,
            *page,
            category.as_deref(),
            search.as_deref(),
            *sort_index,
        ),
        Screen::EditWarp { warp_id } => {
            let Some(view) = state.storage.get_warp_view_by_id(*warp_id).ok().flatten() else {
                let _ = Player::new(player).send(
                    bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", "")])),
                );
                return Ok(());
            };
            build_edit_warp_menu(&bundle, &view)
        }
        Screen::Favorites { page } => {
            build_simple_warps_list_menu(state, &bundle, &bundle.guis.favorites, &player_uuid_str, *page, true)
        }
        Screen::Recents { page } => {
            build_simple_warps_list_menu(state, &bundle, &bundle.guis.recents, &player_uuid_str, *page, false)
        }
        Screen::RateWarp { warp_id } => {
            let Some(view) = state.storage.get_warp_view_by_id(*warp_id).ok().flatten() else {
                let _ = Player::new(player).send(
                    bundle.prefixed(&bundle.lang.get("errors.not-found", &[("warp", "")])),
                );
                return Ok(());
            };
            let is_fav = state
                .storage
                .is_favorite(&player_uuid_str, *warp_id)
                .unwrap_or(false);
            let given = state
                .storage
                .get_player_rating(*warp_id, &player_uuid_str)
                .ok()
                .flatten();
            build_rate_warp_menu(&bundle, &view, is_fav, given)
        }
        Screen::Whitelist { warp_id, page } => {
            let Some(view) = state.storage.get_warp_view_by_id(*warp_id).ok().flatten() else {
                return Ok(());
            };
            let entries = state
                .storage
                .list_access(*warp_id, AccessKind::Whitelist)
                .unwrap_or_default();
            build_access_list_menu(
                &bundle,
                &bundle.guis.whitelist,
                &view,
                &entries,
                AccessKind::Whitelist,
                *page,
            )
        }
        Screen::Blacklist { warp_id, page } => {
            let Some(view) = state.storage.get_warp_view_by_id(*warp_id).ok().flatten() else {
                return Ok(());
            };
            let entries = state
                .storage
                .list_access(*warp_id, AccessKind::Blacklist)
                .unwrap_or_default();
            build_access_list_menu(
                &bundle,
                &bundle.guis.blacklist,
                &view,
                &entries,
                AccessKind::Blacklist,
                *page,
            )
        }
    };

    let _ = title_str;
    let clamped_rows = rows.clamp(1, 6);
    let menu_type = format!("minecraft:generic_9x{clamped_rows}");
    let container_id = ctx.player(player).open(&menu)?;
    state.gui.sessions.open(
        player,
        container_id,
        screen.menu_id(),
        menu_type,
        GuiSessionData {
            screen,
            history,
            top_size: clamped_rows * 9,
            bindings,
        },
    );
    Ok(())
}

// ============================================================================
// Menu Builders
// ============================================================================

fn build_categories_menu(
    state: &PluginState,
    bundle: &PluginConfigBundle,
    player_uuid: &str,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let tpl = &bundle.guis.categories;
    let total_warps = state.storage.total_warp_count().unwrap_or(0).to_string();
    let fav_warps = state
        .storage
        .player_favorite_count(player_uuid)
        .unwrap_or(0)
        .to_string();
    let my_warps = state
        .storage
        .player_warp_count(player_uuid)
        .unwrap_or(0)
        .to_string();

    let replace = |s: &str| -> String {
        s.replace("%total_warps%", &total_warps)
            .replace("%favorite_warps%", &fav_warps)
            .replace("%my_warps%", &my_warps)
    };

    let title = replace(&tpl.title);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_static_item(item, &replace)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    (title, rows, menu, bindings)
}

#[allow(clippy::too_many_arguments)]
fn build_warps_menu(
    state: &PluginState,
    bundle: &PluginConfigBundle,
    player: Uuid,
    player_uuid: &str,
    my_warps_only: bool,
    page: usize,
    category: Option<&str>,
    search: Option<&str>,
    sort_index: usize,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let tpl = if my_warps_only {
        &bundle.guis.my_warps
    } else {
        &bundle.guis.warps
    };
    let mut views = if my_warps_only {
        state
            .storage
            .list_owner_warp_views(player_uuid)
            .unwrap_or_default()
    } else {
        state.storage.list_all_warp_views().unwrap_or_default()
    };

    if !my_warps_only {
        let bypass = Player::new(player)
            .has_permission("adminsuite.playerwarps.bypass-access")
            .unwrap_or(false)
            || Player::new(player)
                .has_permission("adminsuite.playerwarps.admin")
                .unwrap_or(false);
        views.retain(|v| {
            bypass
                || v.warp.owner_uuid.eq_ignore_ascii_case(player_uuid)
                || v.warp.access_mode != AccessMode::Private
        });
    }

    if let Some(cat) = category
        && !cat.is_empty()
        && !cat.eq_ignore_ascii_case("all")
    {
        views.retain(|v| v.warp.category.eq_ignore_ascii_case(cat));
    }

    if let Some(q) = search
        && !q.trim().is_empty()
    {
        let needle = q.trim().to_ascii_lowercase();
        views.retain(|v| {
            v.warp.name.to_ascii_lowercase().contains(&needle)
                || v.warp.owner_name.to_ascii_lowercase().contains(&needle)
        });
    }

    let sort_mode = bundle
        .config
        .sort_modes
        .get(sort_index)
        .cloned()
        .unwrap_or_else(|| bundle.config.default_sort_mode());
    let viewer_loc = Player::new(player).position().ok().and_then(|pos| {
        let wname = super::world_folder_name(pos.world)?;
        Some((wname, pos.pos.x, pos.pos.y, pos.pos.z))
    });
    let viewer_ref = viewer_loc
        .as_ref()
        .map(|(w, x, y, z)| (w.as_str(), *x, *y, *z));
    sort_warp_views(&mut views, &sort_mode, viewer_ref);

    let content_slots = tpl.content_slots();
    let per_page = content_slots.len().max(1);
    let total_pages = views.len().div_ceil(per_page).max(1);
    let clamped_page = page.min(total_pages - 1);

    let total_warps = state.storage.total_warp_count().unwrap_or(0).to_string();
    let my_warps = state
        .storage
        .player_warp_count(player_uuid)
        .unwrap_or(0)
        .to_string();
    let cat_selected = match category {
        Some(c) if !c.is_empty() && !c.eq_ignore_ascii_case("all") => {
            bundle.category_display_name(c)
        }
        _ => bundle.lang.placeholders.no_category.clone(),
    };
    let search_selected = match search {
        Some(q) if !q.trim().is_empty() => q.to_owned(),
        _ => bundle.lang.placeholders.no_search.clone(),
    };
    let page_one = (clamped_page + 1).to_string();
    let pages_str = total_pages.to_string();

    let replace = |s: &str| -> String {
        s.replace("%page%", &page_one)
            .replace("%pages%", &pages_str)
            .replace("%my_warps%", &my_warps)
            .replace("%total_warps%", &total_warps)
            .replace("%sorting_selected%", &sort_mode.display_name)
            .replace("%category_selected%", &cat_selected)
            .replace("%search%", &search_selected)
    };

    let title = replace(&tpl.title);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_static_item(item, &replace)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    let start = clamped_page * per_page;
    for (slot_idx, view) in views.iter().skip(start).take(per_page).enumerate() {
        let Some(&slot) = content_slots.get(slot_idx) else {
            break;
        };
        if let Some(stack) = build_warp_entry_item(bundle, tpl.entry_template.as_ref(), view) {
            menu = menu.set(slot, stack);
            bindings.insert(slot, SlotBinding::WarpEntry { warp_id: view.warp.id });
        }
    }

    (title, rows, menu, bindings)
}

fn build_simple_warps_list_menu(
    state: &PluginState,
    bundle: &PluginConfigBundle,
    tpl: &GuiTemplate,
    player_uuid: &str,
    page: usize,
    favorites: bool,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let views = if favorites {
        state
            .storage
            .list_favorite_warp_views(player_uuid)
            .unwrap_or_default()
    } else {
        state
            .storage
            .list_recent_warp_views(player_uuid)
            .unwrap_or_default()
    };

    let content_slots = tpl.content_slots();
    let per_page = content_slots.len().max(1);
    let total_pages = views.len().div_ceil(per_page).max(1);
    let clamped_page = page.min(total_pages - 1);
    let page_one = (clamped_page + 1).to_string();
    let pages_str = total_pages.to_string();

    let replace = |s: &str| -> String {
        s.replace("%page%", &page_one)
            .replace("%pages%", &pages_str)
    };

    let title = replace(&tpl.title);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_static_item(item, &replace)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    let start = clamped_page * per_page;
    for (slot_idx, view) in views.iter().skip(start).take(per_page).enumerate() {
        let Some(&slot) = content_slots.get(slot_idx) else {
            break;
        };
        if let Some(stack) = build_warp_entry_item(bundle, tpl.entry_template.as_ref(), view) {
            menu = menu.set(slot, stack);
            bindings.insert(slot, SlotBinding::WarpEntry { warp_id: view.warp.id });
        }
    }

    (title, rows, menu, bindings)
}

fn build_edit_warp_menu(
    bundle: &PluginConfigBundle,
    view: &WarpView,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let tpl = &bundle.guis.edit_warp;
    let title = bundle.apply_warp_placeholders(&tpl.title, view, None);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        let replace = |s: &str| bundle.apply_warp_placeholders(s, view, None);
        let lore_lines = bundle.expand_warp_lore(&item.lore, view, None);
        let mat_str = if item.material.is_empty() {
            "STONE"
        } else {
            &item.material
        };
        let name_str = replace(&item.name);
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_custom_stack(mat_str, None, &name_str, &lore_lines, item.glow)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    (title, rows, menu, bindings)
}

fn build_rate_warp_menu(
    bundle: &PluginConfigBundle,
    view: &WarpView,
    is_fav: bool,
    given_rating: Option<u8>,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let tpl = &bundle.guis.rate_warp;
    let title = bundle.apply_warp_placeholders(&tpl.title, view, given_rating);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        let effective = if item.key == "favorite" {
            if is_fav {
                item.state_favorite.as_deref().unwrap_or(item)
            } else {
                item.state_not_favorite.as_deref().unwrap_or(item)
            }
        } else {
            item
        };
        let name = bundle.apply_warp_placeholders(&effective.name, view, given_rating);
        let lore = bundle.expand_warp_lore(&effective.lore, view, given_rating);
        let mat = if effective.material.is_empty() {
            &item.material
        } else {
            &effective.material
        };
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_custom_stack(mat, None, &name, &lore, effective.glow)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    (title, rows, menu, bindings)
}

fn build_access_list_menu(
    bundle: &PluginConfigBundle,
    tpl: &GuiTemplate,
    view: &WarpView,
    entries: &[WarpAccessEntry],
    kind: AccessKind,
    page: usize,
) -> (String, u32, Menu, HashMap<u32, SlotBinding>) {
    let content_slots = tpl.content_slots();
    let per_page = content_slots.len().max(1);
    let total_pages = entries.len().div_ceil(per_page).max(1);
    let clamped_page = page.min(total_pages - 1);
    let page_one = (clamped_page + 1).to_string();
    let pages_str = total_pages.to_string();

    let replace = |s: &str| -> String {
        bundle
            .apply_warp_placeholders(s, view, None)
            .replace("%page%", &page_one)
            .replace("%pages%", &pages_str)
    };

    let title = replace(&tpl.title);
    let rows = tpl.rows.clamp(1, 6);
    let mut menu = Menu::chest(rows, format_text(&title));
    let mut bindings = HashMap::new();

    for item in &tpl.items {
        for &slot in &item.slots {
            if slot < rows * 9
                && let Some(stack) = build_static_item(item, &replace)
            {
                menu = menu.set(slot, stack);
                if item.key != "filler" {
                    bindings.insert(
                        slot,
                        SlotBinding::Button {
                            key: item.key.clone(),
                            actions: item.actions.clone(),
                        },
                    );
                }
            }
        }
    }

    let entry_tpl = tpl.entry_template.as_ref();
    let start = clamped_page * per_page;
    for (slot_idx, entry) in entries.iter().skip(start).take(per_page).enumerate() {
        let Some(&slot) = content_slots.get(slot_idx) else {
            break;
        };
        let added_date = bundle.format_timestamp(entry.added_at);
        let disp_name = if entry.target_name.is_empty() {
            entry.target_uuid.clone()
        } else {
            entry.target_name.clone()
        };
        let mat = entry_tpl
            .map(|e| e.material.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or(match kind {
                AccessKind::Whitelist => "WHITE_CANDLE",
                AccessKind::Blacklist => "BLACK_CANDLE",
            });
        let name = entry_tpl
            .map(|e| e.name.replace("%player%", &disp_name))
            .unwrap_or_else(|| format!("&#33EEBB&l{disp_name}"));
        let lore: Vec<String> = entry_tpl
            .map(|e| {
                e.lore
                    .iter()
                    .map(|l| {
                        l.replace("%player%", &disp_name)
                            .replace("%added-date%", &added_date)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(stack) = build_custom_stack(mat, Some(&disp_name), &name, &lore, false) {
            menu = menu.set(slot, stack);
            bindings.insert(
                slot,
                SlotBinding::AccessEntry {
                    warp_id: view.warp.id,
                    target_uuid: entry.target_uuid.clone(),
                    target_name: disp_name,
                    kind,
                },
            );
        }
    }

    (title, rows, menu, bindings)
}

// ============================================================================
// Item Construction Helpers
// ============================================================================

fn build_static_item(item: &GuiItemTemplate, replace: &dyn Fn(&str) -> String) -> Option<ItemStack> {
    let mat = if item.material.is_empty() {
        "STONE"
    } else {
        &item.material
    };
    let name = replace(&item.name);
    let lore: Vec<String> = item.lore.iter().map(|l| replace(l)).collect();
    build_custom_stack(mat, None, &name, &lore, item.glow)
}

fn build_warp_entry_item(
    bundle: &PluginConfigBundle,
    entry_tpl: Option<&GuiItemTemplate>,
    view: &WarpView,
) -> Option<ItemStack> {
    let mat = if !view.warp.icon.is_empty() {
        view.warp.icon.as_str()
    } else if view.warp.is_server_warp {
        "BEACON"
    } else {
        bundle.config.default_material.as_str()
    };
    let name_tpl = entry_tpl
        .map(|e| e.name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("&#33EEBB&l%name%");
    let mut name = bundle.apply_warp_placeholders(name_tpl, view, None);
    let mut lore = entry_tpl
        .map(|e| bundle.expand_warp_lore(&e.lore, view, None))
        .unwrap_or_default();
    if view.warp.is_server_warp {
        name = format!("&6[Server] {name}");
        lore.insert(0, "&e★ Official Server Warp".to_owned());
    }
    build_custom_stack(
        mat,
        Some(&view.warp.owner_name),
        &name,
        &lore,
        view.warp.is_server_warp,
    )
}

/// Normalizes a Bukkit/Vanilla material identifier to `minecraft:<lower>` and builds an [`ItemStack`].
pub fn build_custom_stack(
    material: &str,
    skull_owner: Option<&str>,
    display_name: &str,
    lore: &[String],
    glow: bool,
) -> Option<ItemStack> {
    let normalized = normalize_material_id(material);
    let stack = ItemStack::of(&normalized, 1)
        .or_else(|_| ItemStack::of("minecraft:stone", 1))
        .ok()?;
    let mut meta = ItemMeta::new();
    if normalized == "minecraft:player_head"
        && let Some(owner) = skull_owner
        && !owner.trim().is_empty()
    {
        meta = meta.profile(&Profile::named(owner.trim()));
    }
    if !display_name.is_empty() {
        meta = meta.name(format_text(display_name));
    }
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| format_text(l)).collect();
        meta = meta.lore(lines);
    }
    if glow {
        meta = meta.glint(true);
    }
    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }
    Some(stack)
}

/// Normalizes a material string (e.g. `ENDER_PEARL`, `minecraft:oak_planks`) to a lowercase namespaced id.
#[must_use]
pub fn normalize_material_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return "minecraft:stone".to_owned();
    }
    if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

// ============================================================================
// Event Handlers (Click, Drag, Close, Chat Prompts)
// ============================================================================

/// Handles inventory clicks inside any tracked PlayerWarps GUI.
pub fn handle_inventory_click(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    e: &mut ClickEvent<'_>,
) -> Result<()> {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return Ok(());
    }
    let player = e.player();
    if !state.gui.sessions.matches_menu_type(player, e.menu_type()) {
        return Ok(());
    }
    let Some(session) = state.gui.sessions.get_cloned(player) else {
        return Ok(());
    };

    LockedSlots::top(session.data.top_size).guard_click(e);

    // Special AxPlayerWarps feature: clicking an item in the bottom inventory while in `edit-warp`
    // changes the warp's icon to that item's material!
    if e.slot() >= session.data.top_size as i32
        && let Screen::EditWarp { warp_id } = session.data.screen
    {
        e.cancel();
        if let Ok(key) = e.item().kind()
            && let Ok(mat_name) = key.name()
            && mat_name != "minecraft:air"
        {
            let short = mat_name
                .strip_prefix("minecraft:")
                .unwrap_or(&mat_name)
                .to_ascii_uppercase();
            if state.storage.update_icon(warp_id, &short).is_ok() {
                let bundle = state.bundle.read().clone();
                let _ = Player::new(player)
                    .send(bundle.prefixed(&bundle.lang.get("editor.update-icon", &[])));
                play_ui_sound(player, "ui.button.click|1|1");
                defer_open_screen(state, player,
                    session.data.screen,
                    session.data.history,
                );
            }
        }
        return Ok(());
    }

    if e.slot() < 0 || (e.slot() as u32) >= session.data.top_size {
        return Ok(());
    }

    let slot = e.slot() as u32;
    let Some(binding) = session.data.bindings.get(&slot).cloned() else {
        return Ok(());
    };

    let is_shift = e.click() == click::QUICK_MOVE;
    let is_right = e.button() == 1;
    let bundle = state.bundle.read().clone();

    match binding {
        SlotBinding::WarpEntry { warp_id } => {
            play_ui_sound(player, "ui.button.click|1|1");
            if is_right {
                let mut next_history = session.data.history.clone();
                next_history.push(session.data.screen.clone());
                let next_screen = match session.data.screen {
                    Screen::MyWarps { .. } => Screen::EditWarp { warp_id },
                    _ => Screen::RateWarp { warp_id },
                };
                defer_open_screen(state, player, next_screen, next_history);
            } else if let Ok(Some(warp)) = state.storage.get_warp_by_id(warp_id) {
                state.gui.sessions.close(player);
                abi_support::menu::defer_close_menu(player);
                {
                    let st = Arc::clone(state);
                    let w = warp.clone();
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        teleport::initiate_teleport(&st, pctx, player, &w);
                        Ok(())
                    });
                }
            }
        }
        SlotBinding::AccessEntry {
            warp_id,
            target_uuid,
            target_name,
            kind,
        } => {
            let Some(warp) = state.storage.get_warp_by_id(warp_id).ok().flatten() else {
                return Ok(());
            };
            let p_handle = Player::new(player);
            let p_uuid_str = format_uuid(player);
            let is_admin = p_handle.has_permission("adminsuite.playerwarps.admin").unwrap_or(false);
            if !is_admin && !warp.owner_uuid.eq_ignore_ascii_case(&p_uuid_str) {
                let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.not-your-warp", &[])));
                return Ok(());
            }
            play_ui_sound(player, "ui.button.click|1|1");
            if state
                .storage
                .remove_access(warp_id, &target_uuid, kind)
                .unwrap_or(false)
            {
                let lang_key = match kind {
                    AccessKind::Whitelist => "whitelist.remove",
                    AccessKind::Blacklist => "blacklist.remove",
                };
                let _ = Player::new(player).send(
                    bundle.prefixed(&bundle.lang.get(lang_key, &[("player", &target_name)])),
                );
                defer_open_screen(state, player,
                    session.data.screen,
                    session.data.history,
                );
            }
        }
        SlotBinding::Button { key, actions } => {
            handle_button_click(
                state,
                ctx,
                player,
                &bundle,
                session.data.screen,
                session.data.history,
                &key,
                &actions,
                is_shift,
                is_right,
            )?;
        }
    }

    Ok(())
}

/// Handles inventory drag inside tracked PlayerWarps GUIs.
pub fn handle_inventory_drag(state: &PluginState, e: &mut DragEvent<'_>) {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return;
    }
    let player = e.player();
    if let Some(session) = state.gui.sessions.get_cloned(player)
        && session.menu_type == e.menu_type()
    {
        LockedSlots::top(session.data.top_size).guard_drag(e);
    }
}

/// Handles inventory close events cleanly (guarded by `container_id`).
pub fn handle_inventory_close(state: &PluginState, e: &MenuEvent<'_>) {
    state.gui.sessions.close_if_container(e.player(), e.container());
}

#[allow(clippy::too_many_arguments)]
fn handle_button_click(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    bundle: &PluginConfigBundle,
    screen: Screen,
    history: Vec<Screen>,
    key: &str,
    actions: &[String],
    is_shift: bool,
    is_right: bool,
) -> Result<()> {
    // Play configured sound actions immediately.
    for act in actions {
        if let Some(sound_spec) = act.strip_prefix("[SOUND]").map(str::trim) {
            play_ui_sound(player, sound_spec);
        } else if let Some(msg) = act.strip_prefix("[MESSAGE]").map(str::trim) {
            let _ = Player::new(player).send(format_text(msg));
        }
    }

    // Handle generic configured actions first (`[MENU]`, `[CATEGORY]`, `[PAGE]`, `[REFRESH]`, `[BACK]`).
    for act in actions {
        let trimmed = act.trim();
        if let Some(target_menu) = trimmed.strip_prefix("[MENU]").map(str::trim) {
            match target_menu.to_ascii_lowercase().as_str() {
                "close" => {
                    state.gui.sessions.close(player);
                    abi_support::menu::defer_close_menu(player);
                    return Ok(());
                }
                "warps" => {
                    let next = Screen::Warps {
                        page: 0,
                        category: None,
                        search: None,
                        sort_index: bundle.config.default_sort_index,
                    };
                    { defer_open_screen(state, player, next, push_history(history, screen)); return Ok(()); }
                }
                "my-warps" => {
                    let next = Screen::MyWarps {
                        page: 0,
                        category: None,
                        search: None,
                        sort_index: bundle.config.default_sort_index,
                    };
                    { defer_open_screen(state, player, next, push_history(history, screen)); return Ok(()); }
                }
                "categories" => {
                    { defer_open_screen(state, player,
                        Screen::Categories,
                        push_history(history, screen),
                    ); return Ok(()); }
                }
                "favorites" => {
                    { defer_open_screen(state, player,
                        Screen::Favorites { page: 0 },
                        push_history(history, screen),
                    ); return Ok(()); }
                }
                "recents" => {
                    { defer_open_screen(state, player,
                        Screen::Recents { page: 0 },
                        push_history(history, screen),
                    ); return Ok(()); }
                }
                _ => {}
            }
        } else if let Some(cat_arg) = trimmed.strip_prefix("[CATEGORY]").map(str::trim) {
            let cat_filter = if cat_arg.eq_ignore_ascii_case("all") {
                None
            } else {
                Some(cat_arg.to_owned())
            };
            let next = Screen::Warps {
                page: 0,
                category: cat_filter,
                search: None,
                sort_index: bundle.config.default_sort_index,
            };
            { defer_open_screen(state, player, next, push_history(history, screen)); return Ok(()); }
        } else if let Some(page_dir) = trimmed.strip_prefix("[PAGE]").map(str::trim) {
            let next_screen = adjust_page(screen, page_dir.eq_ignore_ascii_case("next"));
            { defer_open_screen(state, player, next_screen, history); return Ok(()); }
        } else if trimmed.eq_ignore_ascii_case("[REFRESH]") {
            if state
                .gui
                .check_refresh_cooldown(player, bundle.config.gui_refresh_cooldown_ms)
            {
                { defer_open_screen(state, player, screen, history); return Ok(()); }
            }
            return Ok(());
        } else if trimmed.eq_ignore_ascii_case("[BACK]") {
            let mut hist = history;
            if let Some(prev) = hist.pop() {
                { defer_open_screen(state, player, prev, hist); return Ok(()); }
            }
            { let st = Arc::clone(state); abi_support::menu::defer_on_player(player, move |pctx| { let _ = open_default_gui(&st, pctx, player); Ok(()) }); return Ok(()); }
        }
    }

    // Screen-specific semantic buttons
    match screen {
        Screen::Warps {
            page: _,
            category,
            search,
            sort_index,
        } => {
            handle_warps_toolbar_button(
                state,
                ctx,
                player,
                bundle,
                false,
                category,
                search,
                sort_index,
                history,
                key,
                is_shift,
                is_right,
            )?;
        }
        Screen::MyWarps {
            page: _,
            category,
            search,
            sort_index,
        } => {
            handle_warps_toolbar_button(
                state,
                ctx,
                player,
                bundle,
                true,
                category,
                search,
                sort_index,
                history,
                key,
                is_shift,
                is_right,
            )?;
        }
        Screen::EditWarp { warp_id } => {
            handle_edit_warp_button(
                state, ctx, player, bundle, warp_id, history, key, is_shift, is_right,
            )?;
        }
        Screen::RateWarp { warp_id } => {
            handle_rate_warp_button(
                state, ctx, player, bundle, warp_id, history, key, is_right,
            )?;
        }
        Screen::Whitelist { warp_id, .. } => {
            handle_access_button(
                state,
                ctx,
                player,
                bundle,
                warp_id,
                AccessKind::Whitelist,
                history,
                key,
                is_shift,
                is_right,
            )?;
        }
        Screen::Blacklist { warp_id, .. } => {
            handle_access_button(
                state,
                ctx,
                player,
                bundle,
                warp_id,
                AccessKind::Blacklist,
                history,
                key,
                is_shift,
                is_right,
            )?;
        }
        Screen::Categories | Screen::Favorites { .. } | Screen::Recents { .. } => {}
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_warps_toolbar_button(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    bundle: &PluginConfigBundle,
    my_warps: bool,
    category: Option<String>,
    search: Option<String>,
    sort_index: usize,
    history: Vec<Screen>,
    key: &str,
    is_shift: bool,
    is_right: bool,
) -> Result<()> {
    let make_screen = |cat: Option<String>, srch: Option<String>, sidx: usize| {
        if my_warps {
            Screen::MyWarps {
                page: 0,
                category: cat,
                search: srch,
                sort_index: sidx,
            }
        } else {
            Screen::Warps {
                page: 0,
                category: cat,
                search: srch,
                sort_index: sidx,
            }
        }
    };

    match key {
        "sorting" => {
            let count = bundle.config.sort_modes.len().max(1);
            let next_idx = if is_shift {
                bundle.config.default_sort_index
            } else if is_right {
                if sort_index == 0 {
                    count - 1
                } else {
                    sort_index - 1
                }
            } else {
                (sort_index + 1) % count
            };
            defer_open_screen(state, player, make_screen(category, search, next_idx), history);
        }
        "category" => {
            let next_cat = if is_shift || bundle.config.categories.is_empty() {
                None
            } else {
                cycle_category_option(&bundle.config.categories, category.as_deref(), !is_right)
            };
            defer_open_screen(state, player, make_screen(next_cat, search, sort_index), history);
        }
        "search" => {
            if is_shift {
                let _ = Player::new(player)
                    .send(bundle.prefixed(&bundle.lang.get("search.reset", &[])));
                defer_open_screen(state, player, make_screen(category, None, sort_index), history);
            } else {
                let return_screen = make_screen(category, search, sort_index);
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.search.chat,
                    ChatPrompt::Search {
                        return_screen,
                        history,
                    },
                );
            }
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_edit_warp_button(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    bundle: &PluginConfigBundle,
    warp_id: i64,
    history: Vec<Screen>,
    key: &str,
    is_shift: bool,
    is_right: bool,
) -> Result<()> {
    let Some(warp) = state.storage.get_warp_by_id(warp_id).ok().flatten() else {
        return Ok(());
    };
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);
    let is_admin = p_handle.has_permission("adminsuite.playerwarps.admin").unwrap_or(false);
    if !is_admin && !warp.owner_uuid.eq_ignore_ascii_case(&p_uuid_str) {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.not-your-warp", &[])));
        return Ok(());
    }

    match key {
        "delete" => {
            if is_shift && is_right {
                let _ = state.storage.delete_warp(warp_id);
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("delete.deleted", &[("warp", &warp.name)])),
                );
                let mut hist = history;
                let back = hist.pop().unwrap_or(Screen::MyWarps {
                    page: 0,
                    category: None,
                    search: None,
                    sort_index: bundle.config.default_sort_index,
                });
                defer_open_screen(state, player, back, hist);
            }
        }
        "name-icon" => {
            if is_shift && is_right {
                let _ = state.storage.update_icon(warp_id, "");
                let _ = p_handle
                    .send(bundle.prefixed(&bundle.lang.get("editor.remove-icon", &[])));
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            } else {
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.rename.chat,
                    ChatPrompt::Rename { warp_id, history },
                );
            }
        }
        "description" => {
            if is_shift && is_right {
                let _ = state.storage.update_description(warp_id, "");
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            } else if is_right {
                let mut lines: Vec<&str> = warp.description.lines().collect();
                lines.pop();
                let next_desc = lines.join("\n");
                let _ = state.storage.update_description(warp_id, &next_desc);
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            } else {
                let current_lines = if warp.description.is_empty() {
                    0
                } else {
                    warp.description.lines().count()
                };
                if current_lines >= bundle.config.warp_description.max_lines {
                    let _ = p_handle
                        .send(bundle.prefixed(&bundle.lang.get("errors.max-lines", &[])));
                    return Ok(());
                }
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.add_line.chat,
                    ChatPrompt::AddDescriptionLine { warp_id, history },
                );
            }
        }
        "category" => {
            let next_cat = if is_shift && is_right {
                String::new()
            } else {
                cycle_category_option(
                    &bundle.config.categories,
                    (!warp.category.is_empty()).then_some(warp.category.as_str()),
                    is_right,
                )
                .unwrap_or_default()
            };
            let _ = state.storage.update_category(warp_id, &next_cat);
            defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
        }
        "location" => {
            if let Ok(loc) = Player::new(player).position()
                && let Some(world_name) = super::world_folder_name(loc.world)
            {
                if bundle.config.is_world_disallowed(&world_name) {
                    let _ = p_handle.send(
                        bundle.prefixed(&bundle.lang.get("errors.disallowed-world", &[])),
                    );
                    return Ok(());
                }
                let _ = state.storage.update_location(
                    warp_id,
                    &world_name,
                    loc.pos.x,
                    loc.pos.y,
                    loc.pos.z,
                    loc.yaw,
                    loc.pitch,
                );
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("editor.update-location", &[])),
                );
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            }
        }
        "access" => {
            let next_mode = if is_shift && is_right {
                AccessMode::Public
            } else if is_right {
                warp.access_mode.next()
            } else {
                warp.access_mode.prev()
            };
            let _ = state.storage.update_access_mode(warp_id, next_mode);
            defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
        }
        "price" => {
            if is_shift && is_right {
                let _ = state.storage.update_price(warp_id, 0.0, &warp.currency);
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            } else if is_shift {
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.price.chat,
                    ChatPrompt::Price { warp_id, history },
                );
            } else {
                let next_cur =
                    economy::cycle_currency(&bundle.currencies, &warp.currency, is_right);
                let _ = state
                    .storage
                    .update_price(warp_id, warp.teleport_price, &next_cur);
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            }
        }
        "transfer" => {
            if is_shift && is_right {
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.transfer.chat,
                    ChatPrompt::TransferOwner { warp_id, history },
                );
            }
        }
        "whitelist" => {
            let next_hist = push_history(history, Screen::EditWarp { warp_id });
            defer_open_screen(state, player,
                Screen::Whitelist { warp_id, page: 0 },
                next_hist,
            );
        }
        "blacklist" => {
            let next_hist = push_history(history, Screen::EditWarp { warp_id });
            defer_open_screen(state, player,
                Screen::Blacklist { warp_id, page: 0 },
                next_hist,
            );
        }
        "bank" => {
            let withdrawn = state.storage.withdraw_earned(warp_id).unwrap_or(0.0);
            if !withdrawn.is_finite() || withdrawn <= 0.0 {
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("errors.nothing-withdrawable", &[])),
                );
            } else {
                let name = p_handle.name().unwrap_or_default();
                match economy::deposit(&bundle.currencies, player, &name, &warp.currency, withdrawn)
                {
                    ChargeOutcome::Ok => {
                        let price_str = bundle.format_price(withdrawn, &warp.currency);
                        let _ = p_handle.send(
                            bundle.prefixed(&bundle.lang.get("money.got", &[("price", &price_str)])),
                        );
                    }
                    ChargeOutcome::InsufficientFunds | ChargeOutcome::Unavailable => {
                        // Refund earned bank balance back into SQLite so player never loses funds.
                        let _ = state.storage.refund_earned(warp_id, withdrawn);
                        let _ = p_handle.send(format_text(
                            "&cCurrency provider unavailable; your warp bank balance was restored.",
                        ));
                    }
                }
                defer_open_screen(state, player, Screen::EditWarp { warp_id }, history);
            }
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_rate_warp_button(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    bundle: &PluginConfigBundle,
    warp_id: i64,
    history: Vec<Screen>,
    key: &str,
    is_right: bool,
) -> Result<()> {
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);
    match key {
        "rate" => {
            if is_right {
                if state
                    .storage
                    .remove_rating(warp_id, &p_uuid_str)
                    .unwrap_or(false)
                {
                    let _ = p_handle
                        .send(bundle.prefixed(&bundle.lang.get("rate.remove", &[])));
                }
                defer_open_screen(state, player, Screen::RateWarp { warp_id }, history);
            } else {
                begin_chat_prompt(
                    state,
                    ctx,
                    player,
                    &bundle.input.rate.chat,
                    ChatPrompt::Rate {
                        warp_id,
                        return_screen: Screen::RateWarp { warp_id },
                        history,
                    },
                );
            }
        }
        "teleport" => {
            if let Ok(Some(warp)) = state.storage.get_warp_by_id(warp_id) {
                state.gui.sessions.close(player);
                abi_support::menu::defer_close_menu(player);
                {
                    let st = Arc::clone(state);
                    let w = warp.clone();
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        teleport::initiate_teleport(&st, pctx, player, &w);
                        Ok(())
                    });
                }
            }
        }
        "favorite" => {
            let now_fav = state
                .storage
                .toggle_favorite(&p_uuid_str, warp_id)
                .unwrap_or(false);
            let msg_key = if now_fav {
                "favorite.add"
            } else {
                "favorite.remove"
            };
            let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(msg_key, &[])));
            defer_open_screen(state, player, Screen::RateWarp { warp_id }, history);
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_access_button(
    state: &Arc<PluginState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    bundle: &PluginConfigBundle,
    warp_id: i64,
    kind: AccessKind,
    history: Vec<Screen>,
    key: &str,
    is_shift: bool,
    is_right: bool,
) -> Result<()> {
    if key != "add" {
        return Ok(());
    }
    let Some(warp) = state.storage.get_warp_by_id(warp_id).ok().flatten() else {
        return Ok(());
    };
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);
    let is_admin = p_handle.has_permission("adminsuite.playerwarps.admin").unwrap_or(false);
    if !is_admin && !warp.owner_uuid.eq_ignore_ascii_case(&p_uuid_str) {
        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get("errors.not-your-warp", &[])));
        return Ok(());
    }
    if is_shift && is_right {
        let _ = state.storage.clear_access(warp_id, kind);
        let msg_key = match kind {
            AccessKind::Whitelist => "whitelist.clear",
            AccessKind::Blacklist => "blacklist.clear",
        };
        let _ = Player::new(player).send(bundle.prefixed(&bundle.lang.get(msg_key, &[])));
        let next = match kind {
            AccessKind::Whitelist => Screen::Whitelist { warp_id, page: 0 },
            AccessKind::Blacklist => Screen::Blacklist { warp_id, page: 0 },
        };
        { defer_open_screen(state, player, next, history); return Ok(()); }
    }

    begin_chat_prompt(
        state,
        ctx,
        player,
        &bundle.input.add_player.chat,
        ChatPrompt::AddAccessPlayer {
            warp_id,
            kind,
            history,
        },
    );
    Ok(())
}

fn begin_chat_prompt(
    state: &Arc<PluginState>,
    _ctx: &Ctx<'_>,
    player: Uuid,
    lines: &[String],
    prompt: ChatPrompt,
) {
    state.gui.sessions.close(player);
    abi_support::menu::defer_close_menu(player);
    state.gui.prompts.lock().insert(PlayerKey::from(player), prompt);
    let p_handle = Player::new(player);
    for line in lines {
        let _ = p_handle.send(format_text(line));
    }
}

/// Intercepts chat messages from players who have an active GUI input prompt.
pub fn handle_chat_prompt(state: &Arc<PluginState>, ev: &mut PlayerTextEvent<'_>) {
    let player = ev.player();
    let pk = PlayerKey::from(player);
    let Some(prompt) = state.gui.prompts.lock().remove(&pk) else {
        return;
    };
    ev.cancel();

    let raw_input = ev.text().trim().to_owned();
    let bundle = state.bundle.read().clone();
    let p_handle = Player::new(player);
    let p_uuid_str = format_uuid(player);

    if bundle.input.is_cancel_word(&raw_input) {
        let (reopen_screen, hist) = match prompt {
            ChatPrompt::Search {
                return_screen,
                history,
            }
            | ChatPrompt::Rate {
                return_screen,
                history,
                ..
            } => (return_screen, history),
            ChatPrompt::Rename { warp_id, history }
            | ChatPrompt::Price { warp_id, history }
            | ChatPrompt::AddDescriptionLine { warp_id, history }
            | ChatPrompt::TransferOwner { warp_id, history } => {
                (Screen::EditWarp { warp_id }, history)
            }
            ChatPrompt::AddAccessPlayer {
                warp_id,
                kind,
                history,
            } => (
                match kind {
                    AccessKind::Whitelist => Screen::Whitelist { warp_id, page: 0 },
                    AccessKind::Blacklist => Screen::Blacklist { warp_id, page: 0 },
                },
                history,
            ),
        };
        schedule_reopen(state, player, reopen_screen, hist);
        return;
    }

    match prompt {
        ChatPrompt::Search {
            return_screen,
            history,
        } => {
            let _ = p_handle.send(
                bundle.prefixed(&bundle.lang.get("search.show", &[("search", &raw_input)])),
            );
            let updated = match return_screen {
                Screen::Warps {
                    category,
                    sort_index,
                    ..
                } => Screen::Warps {
                    page: 0,
                    category,
                    search: Some(raw_input),
                    sort_index,
                },
                Screen::MyWarps {
                    category,
                    sort_index,
                    ..
                } => Screen::MyWarps {
                    page: 0,
                    category,
                    search: Some(raw_input),
                    sort_index,
                },
                other => other,
            };
            schedule_reopen(state, player, updated, history);
        }
        ChatPrompt::Rate {
            warp_id,
            return_screen,
            history,
        } => {
            match raw_input.parse::<u8>() {
                Ok(stars) if (1..=5).contains(&stars) => {
                    if state.storage.set_rating(warp_id, &p_uuid_str, stars).is_ok() {
                        let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
                            "rate.add",
                            &[("rating", &stars.to_string())],
                        )));
                    }
                }
                _ => {
                    let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
                        "commands.out-of-range",
                        &[("number", &raw_input), ("min", "1"), ("max", "5")],
                    )));
                }
            }
            schedule_reopen(state, player, return_screen, history);
        }
        ChatPrompt::Rename { warp_id, history } => {
            match bundle.config.validate_warp_name(&raw_input) {
                Ok(()) => {
                    match state.storage.rename_warp(
                        warp_id,
                        &raw_input,
                        bundle.config.warp_naming.case_sensitive,
                    ) {
                        Ok(_) => {
                            let _ = p_handle.send(
                                bundle.prefixed(&bundle.lang.get("editor.update-name", &[])),
                            );
                        }
                        Err(_) => {
                            let _ = p_handle.send(
                                bundle.prefixed(&bundle.lang.get("errors.name-exists", &[])),
                            );
                        }
                    }
                }
                Err(err) => {
                    let key = name_err_lang_key(err);
                    let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(key, &[])));
                }
            }
            schedule_reopen(state, player, Screen::EditWarp { warp_id }, history);
        }
        ChatPrompt::Price { warp_id, history } => {
            match raw_input.parse::<f64>() {
                Ok(val) if val.is_finite() && val >= 0.0 => {
                    if let Ok(Some(warp)) = state.storage.get_warp_by_id(warp_id) {
                        let cur = if warp.currency.is_empty() {
                            bundle.currencies.default_currency_name()
                        } else {
                            warp.currency
                        };
                        let _ = state.storage.update_price(warp_id, val, &cur);
                    }
                }
                Ok(_) => {
                    let _ = p_handle
                        .send(bundle.prefixed(&bundle.lang.get("errors.must-be-positive", &[])));
                }
                Err(_) => {
                    let _ = p_handle
                        .send(bundle.prefixed(&bundle.lang.get("errors.not-a-number", &[])));
                }
            }
            schedule_reopen(state, player, Screen::EditWarp { warp_id }, history);
        }
        ChatPrompt::AddDescriptionLine { warp_id, history } => {
            if raw_input.chars().count() > bundle.config.warp_description.max_line_length {
                let max_len = bundle.config.warp_description.max_line_length.to_string();
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("errors.max-length", &[("length", &max_len)])),
                );
            } else if let Ok(Some(warp)) = state.storage.get_warp_by_id(warp_id) {
                let next_desc = if warp.description.is_empty() {
                    raw_input
                } else {
                    format!("{}\n{}", warp.description, raw_input)
                };
                let _ = state.storage.update_description(warp_id, &next_desc);
            }
            schedule_reopen(state, player, Screen::EditWarp { warp_id }, history);
        }
        ChatPrompt::AddAccessPlayer {
            warp_id,
            kind,
            history,
        } => {
            if let Some((target_uuid, target_name)) =
                super::resolve_player_identity(state, &raw_input)
            {
                if target_uuid.eq_ignore_ascii_case(&p_uuid_str) {
                    let err_key = match kind {
                        AccessKind::Whitelist => "errors.whitelist-self",
                        AccessKind::Blacklist => "errors.blacklist-self",
                    };
                    let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(err_key, &[])));
                } else {
                    let _ = state
                        .storage
                        .add_access(warp_id, &target_uuid, &target_name, kind);
                    let ok_key = match kind {
                        AccessKind::Whitelist => "whitelist.add",
                        AccessKind::Blacklist => "blacklist.add",
                    };
                    let _ = p_handle.send(
                        bundle.prefixed(&bundle.lang.get(ok_key, &[("player", &target_name)])),
                    );
                }
            } else {
                let _ = p_handle.send(
                    bundle.prefixed(&bundle.lang.get("errors.player-not-found", &[])),
                );
            }
            let next = match kind {
                AccessKind::Whitelist => Screen::Whitelist { warp_id, page: 0 },
                AccessKind::Blacklist => Screen::Blacklist { warp_id, page: 0 },
            };
            schedule_reopen(state, player, next, history);
        }
        ChatPrompt::TransferOwner { warp_id, history } => {
            if let Ok(Some(warp)) = state.storage.get_warp_by_id(warp_id) {
                if let Some((target_uuid, target_name)) =
                    super::resolve_player_identity(state, &raw_input)
                {
                    if target_uuid.eq_ignore_ascii_case(&p_uuid_str) {
                        let _ = p_handle.send(
                            bundle.prefixed(&bundle.lang.get("errors.transfer-self", &[])),
                        );
                    } else {
                        let current_count =
                            state.storage.player_warp_count(&target_uuid).unwrap_or(0);
                        let target_limit = parse_uuid(&target_uuid).and_then(|u| {
                            resolve_warp_limit(
                                |node| Player::new(u).has_permission(node).unwrap_or(false),
                                bundle.config.default_warp_limit,
                            )
                        });
                        if let Some(lim) = target_limit
                            && current_count >= lim
                        {
                            let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
                                "errors.transfer-failed",
                                &[("warp", &warp.name), ("player", &target_name)],
                            )));
                        } else if state
                            .storage
                            .transfer_owner(warp_id, &target_uuid, &target_name)
                            .is_ok()
                        {
                            let sender_name = p_handle.name().unwrap_or_default();
                            let _ = p_handle.send(bundle.prefixed(&bundle.lang.get(
                                "editor.transferred",
                                &[("player", &target_name)],
                            )));
                            if let Some(target_u) = parse_uuid(&target_uuid) {
                                let _ = Player::new(target_u).send(bundle.prefixed(
                                    &bundle.lang.get(
                                        "editor.new-owner",
                                        &[("player", &sender_name), ("warp", &warp.name)],
                                    ),
                                ));
                            }
                            return;
                        }
                    }
                } else {
                    let _ = p_handle.send(
                        bundle.prefixed(&bundle.lang.get("errors.player-not-found", &[])),
                    );
                }
            }
            schedule_reopen(state, player, Screen::EditWarp { warp_id }, history);
        }
    }
}

fn defer_open_screen(state: &Arc<PluginState>, player: Uuid, screen: Screen, history: Vec<Screen>) {
    let st = Arc::clone(state);
    abi_support::menu::defer_on_player(player, move |ctx| {
        let _ = open_screen(&st, ctx, player, screen, history);
        Ok(())
    });
}

fn schedule_reopen(state: &Arc<PluginState>, player: Uuid, screen: Screen, history: Vec<Screen>) {
    let st = Arc::clone(state);
    let _ = scheduler::run_on(Owner::of_entity(player), 1, move |ctx| {
        let _ = open_screen(&st, ctx, player, screen, history);
        Ok(())
    });
}

fn push_history(mut history: Vec<Screen>, current: Screen) -> Vec<Screen> {
    if history.len() >= 12 {
        history.remove(0);
    }
    history.push(current);
    history
}

fn adjust_page(screen: Screen, next: bool) -> Screen {
    let step = |p: usize| if next { p.saturating_add(1) } else { p.saturating_sub(1) };
    match screen {
        Screen::Warps {
            page,
            category,
            search,
            sort_index,
        } => Screen::Warps {
            page: step(page),
            category,
            search,
            sort_index,
        },
        Screen::MyWarps {
            page,
            category,
            search,
            sort_index,
        } => Screen::MyWarps {
            page: step(page),
            category,
            search,
            sort_index,
        },
        Screen::Favorites { page } => Screen::Favorites { page: step(page) },
        Screen::Recents { page } => Screen::Recents { page: step(page) },
        Screen::Whitelist { warp_id, page } => Screen::Whitelist {
            warp_id,
            page: step(page),
        },
        Screen::Blacklist { warp_id, page } => Screen::Blacklist {
            warp_id,
            page: step(page),
        },
        other => other,
    }
}

fn cycle_category_option(
    categories: &[super::config::CategoryConfig],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if categories.is_empty() {
        return None;
    }
    match current {
        None => {
            if forward {
                Some(categories[0].id.clone())
            } else {
                categories.last().map(|c| c.id.clone())
            }
        }
        Some(cur) => {
            let idx = categories
                .iter()
                .position(|c| c.id.eq_ignore_ascii_case(cur));
            match idx {
                None => Some(categories[0].id.clone()),
                Some(i) => {
                    if forward {
                        if i + 1 < categories.len() {
                            Some(categories[i + 1].id.clone())
                        } else {
                            None
                        }
                    } else if i == 0 {
                        None
                    } else {
                        Some(categories[i - 1].id.clone())
                    }
                }
            }
        }
    }
}

/// Maps a [`NameValidationError`] to its `lang.yml` dotted key.
#[must_use]
pub const fn name_err_lang_key(err: NameValidationError) -> &'static str {
    match err {
        NameValidationError::ContainsSpaces => "errors.disallowed-name-space",
        NameValidationError::InvalidLength => "errors.disallowed-name-length",
        NameValidationError::Disallowed => "errors.disallowed-name-blacklisted",
        NameValidationError::InvalidCharacters => "errors.invalid-name",
    }
}

fn play_ui_sound(player: Uuid, spec: &str) {
    let mut parts = spec.split('|');
    let raw_name = parts.next().unwrap_or("ui.button.click").trim();
    let volume = parts
        .next()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(1.0);
    let pitch = parts
        .next()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(1.0);
    let sound_key = if raw_name.contains(':') {
        raw_name.to_owned()
    } else {
        format!("minecraft:{raw_name}")
    };
    let pos = Player::new(player)
        .position()
        .map(|p| p.pos)
        .unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
    let _ = Player::new(player).sound(&sound_key, sound_source::MASTER, pos, volume, pitch);
}
