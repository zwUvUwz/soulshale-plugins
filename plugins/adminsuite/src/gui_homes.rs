//! Interactive Homes Chest GUI (`Homes.yml` compliant) + Edit Home GUI + chat description prompts.
//!
//! Uses `abi_support::menu::OpenMenuTracker` so clicks never conflict with PlayerWarps or Kits GUIs.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::{OpenMenuTracker, PlayerKey};
use parking_lot::Mutex;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, DragEvent, MenuEvent, PlayerTextEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{LockedSlots, Menu, Player};

use crate::ext_storage::HomeMeta;
use crate::model::{CmiLocation, format_uuid};
use crate::playerwarps::gui::build_custom_stack;
use crate::runtime::{player_location, teleport_with_back};
use crate::state::AdminState;

/// Active screen displayed by [`HomesGuiManager`].
#[derive(Clone, Debug)]
pub enum HomesScreen {
    /// Paginated list of player's homes.
    List {
        /// Zero-based page index.
        page: usize,
        /// Slot -> home name mapping for quick click resolution.
        slot_homes: HashMap<u32, String>,
    },
    /// Edit menu for a single home.
    Edit {
        /// Target home name.
        home_name: String,
        /// Whether delete button requires a second click to confirm.
        confirm_delete: bool,
    },
}

#[derive(Clone, Debug)]
struct HomeSessionData {
    top_size: u32,
    screen: HomesScreen,
}

/// Manages open Homes Chest GUIs and pending description chat prompts.
#[derive(Debug, Default)]
pub struct HomesGuiManager {
    sessions: OpenMenuTracker<HomeSessionData>,
    desc_prompts: Mutex<HashMap<PlayerKey, String>>,
}

impl HomesGuiManager {
    /// Creates an empty manager.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all state for `player` on disconnect.
    pub fn clear_player(&self, player: Uuid) {
        self.sessions.close(player);
        self.desc_prompts.lock().remove(&PlayerKey::from(player));
    }

    /// Clears all tracked sessions on plugin disable.
    pub fn clear_all(&self) {
        self.sessions.clear();
        self.desc_prompts.lock().clear();
    }

    /// Returns `true` if `player` currently has an open Homes GUI.
    #[must_use]
    pub fn has_open(&self, player: Uuid) -> bool {
        self.sessions.get_cloned(player).is_some()
    }

    /// Opens the paginated Homes Chest GUI for `player`.
    pub fn open_list(&self, state: &AdminState, ctx: &Ctx<'_>, player: Uuid, page: usize) -> Result<()> {
        let uuid_str = format_uuid(player);
        let homes_map = state
            .storage
            .get_user_by_uuid(&uuid_str)
            .ok()
            .flatten()
            .map(|r| r.homes_map())
            .unwrap_or_default();
        let metas = state.ext_storage.list_for_player(&uuid_str).unwrap_or_default();
        let cfg = state.config.read().homes.clone();

        // Sort favorites first, then alphabetically
        let mut entries: Vec<(String, CmiLocation, HomeMeta)> = homes_map
            .into_iter()
            .map(|(name, loc)| {
                let meta = metas
                    .get(&name.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| HomeMeta {
                        player_uuid: uuid_str.clone(),
                        home_name: name.clone(),
                        icon: "RED_BED".to_owned(),
                        ..HomeMeta::default()
                    });
                (name, loc, meta)
            })
            .collect();
        entries.sort_by(|a, b| {
            b.2.favorite
                .cmp(&a.2.favorite)
                .then_with(|| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()))
        });

        let rows: u32 = if cfg.expanded { 6 } else { 4 };
        let content_slots: Vec<u32> = if cfg.expanded {
            // 28 inner slots (rows 1..=4, cols 1..=7)
            let mut v = Vec::with_capacity(28);
            for r in 1..=4u32 {
                for c in 1..=7u32 {
                    v.push(r * 9 + c);
                }
            }
            v
        } else {
            // 14 inner slots (rows 1..=2, cols 1..=7)
            let mut v = Vec::with_capacity(14);
            for r in 1..=2u32 {
                for c in 1..=7u32 {
                    v.push(r * 9 + c);
                }
            }
            v
        };

        let per_page = content_slots.len().max(1);
        let total_pages = entries.len().div_ceil(per_page).max(1);
        let cur_page = page.min(total_pages - 1);
        let start = cur_page * per_page;

        let title = Text::legacy(&format!(
            "&8Homes &7({}/{})",
            cur_page + 1,
            total_pages
        ));
        let mut menu = Menu::chest(rows, title);

        // Border infill
        let infill_mat = if cfg.infill_material.is_empty() {
            "WHITE_STAINED_GLASS_PANE"
        } else {
            cfg.infill_material.as_str()
        };
        let top_size = rows * 9;
        for s in 0..top_size {
            if !content_slots.contains(&s)
                && let Some(pane) = build_custom_stack(infill_mat, None, " ", &[], false)
            {
                menu = menu.set(s, pane);
            }
        }

        // Top toolbar buttons (Close, Death, Back)
        if let Some(close) = build_custom_stack("BARRIER", None, "&cClose", &[], false) {
            menu = menu.set(8, close);
        }
        if cfg.death_button
            && let Some(death) = build_custom_stack(
                "TOTEM_OF_UNDYING",
                None,
                "&cDeath Location",
                &["&7Click to teleport to last death (/dback)".to_owned()],
                false,
            )
        {
            menu = menu.set(5, death);
        }
        if cfg.back_button
            && let Some(back) = build_custom_stack(
                "BONE",
                None,
                "&ePrevious Location",
                &["&7Click to return (/back)".to_owned()],
                false,
            )
        {
            menu = menu.set(6, back);
        }

        // Populate home items
        let mut slot_homes = HashMap::new();
        for (idx, (name, loc, meta)) in entries.iter().skip(start).take(per_page).enumerate() {
            let slot = content_slots[idx];
            let star = if meta.favorite { "&6★ " } else { "" };
            let disp = format!("{star}&a&l{name}");
            let mut lore = vec![
                format!("&7World: &f{}", loc.world),
                format!("&7Coords: &f{:.1}, {:.1}, {:.1}", loc.x, loc.y, loc.z),
                format!("&7Visits: &e{}", meta.visits),
            ];
            if !meta.description.is_empty() {
                lore.push(format!("&7Desc: &f{}", meta.description));
            }
            lore.push(String::new());
            lore.push("&eLeft-Click: &aTeleport".to_owned());
            lore.push("&eRight-Click: &bEdit Home".to_owned());

            let mat = if meta.icon.is_empty() {
                "RED_BED"
            } else {
                meta.icon.as_str()
            };
            if let Some(item) = build_custom_stack(mat, None, &disp, &lore, meta.favorite) {
                menu = menu.set(slot, item);
                slot_homes.insert(slot, name.clone());
            }
        }

        // Pagination buttons on bottom row
        let bottom_row = (rows - 1) * 9;
        if cur_page > 0
            && let Some(prev) = build_custom_stack("ARROW", None, "&ePrevious Page", &[], false)
        {
            menu = menu.set(bottom_row + 3, prev);
        }
        if cur_page + 1 < total_pages
            && let Some(next) = build_custom_stack("ARROW", None, "&eNext Page", &[], false)
        {
            menu = menu.set(bottom_row + 5, next);
        }

        let menu_type = format!("minecraft:generic_9x{rows}");
        let cid = ctx.player(player).open(&menu)?;
        self.sessions.open(
            player,
            cid,
            "homes_list",
            menu_type,
            HomeSessionData {
                top_size,
                screen: HomesScreen::List {
                    page: cur_page,
                    slot_homes,
                },
            },
        );
        Ok(())
    }

    /// Opens the Edit Home Chest GUI for `home_name`.
    pub fn open_edit(
        &self,
        state: &AdminState,
        ctx: &Ctx<'_>,
        player: Uuid,
        home_name: &str,
        confirm_delete: bool,
    ) -> Result<()> {
        let uuid_str = format_uuid(player);
        let meta = state
            .ext_storage
            .ensure_home(&uuid_str, home_name)
            .unwrap_or_else(|_| HomeMeta {
                player_uuid: uuid_str.clone(),
                home_name: home_name.to_owned(),
                icon: "RED_BED".to_owned(),
                ..HomeMeta::default()
            });

        let mut menu = Menu::chest(3, Text::legacy(&format!("&8Edit Home: &6{home_name}")));
        for s in 0..27u32 {
            if let Some(pane) =
                build_custom_stack("GRAY_STAINED_GLASS_PANE", None, " ", &[], false)
            {
                menu = menu.set(s, pane);
            }
        }

        if let Some(icon_item) = build_custom_stack(
            if meta.icon.is_empty() { "RED_BED" } else { &meta.icon },
            None,
            "&eChange Icon",
            &[
                format!("&7Current: &f{}", meta.icon),
                "&aClick any item in your inventory below".to_owned(),
                "&ato set it as this home's icon.".to_owned(),
            ],
            false,
        ) {
            menu = menu.set(10, icon_item);
        }

        if let Some(desc_item) = build_custom_stack(
            "WRITABLE_BOOK",
            None,
            "&bSet Description",
            &[
                format!(
                    "&7Current: &f{}",
                    if meta.description.is_empty() {
                        "None"
                    } else {
                        &meta.description
                    }
                ),
                "&eClick to type a new description in chat.".to_owned(),
            ],
            false,
        ) {
            menu = menu.set(11, desc_item);
        }

        if let Some(fav_item) = build_custom_stack(
            if meta.favorite { "NETHER_STAR" } else { "COAL" },
            None,
            if meta.favorite {
                "&6★ Favorited"
            } else {
                "&7Mark as Favorite"
            },
            &["&eClick to toggle favorite star.".to_owned()],
            meta.favorite,
        ) {
            menu = menu.set(12, fav_item);
        }

        if let Some(reloc_item) = build_custom_stack(
            "COMPASS",
            None,
            "&aRelocate Here",
            &["&7Click to move this home to your current position.".to_owned()],
            false,
        ) {
            menu = menu.set(14, reloc_item);
        }

        if let Some(del_item) = build_custom_stack(
            if confirm_delete { "TNT" } else { "RED_CONCRETE" },
            None,
            if confirm_delete {
                "&c&lCLICK AGAIN TO CONFIRM DELETE"
            } else {
                "&cDelete Home"
            },
            &["&7Permanently removes this home.".to_owned()],
            confirm_delete,
        ) {
            menu = menu.set(16, del_item);
        }

        if let Some(back_item) = build_custom_stack("ARROW", None, "&eBack to Homes", &[], false) {
            menu = menu.set(18, back_item);
        }

        let cid = ctx.player(player).open(&menu)?;
        self.sessions.open(
            player,
            cid,
            "homes_edit",
            "minecraft:generic_9x3",
            HomeSessionData {
                top_size: 27,
                screen: HomesScreen::Edit {
                    home_name: home_name.to_owned(),
                    confirm_delete,
                },
            },
        );
        Ok(())
    }

    /// Handles `InventoryClick`. Returns `true` if the event belonged to a Homes GUI.
    pub fn on_click(
        &self,
        state: &Arc<AdminState>,
        ctx: &Ctx<'_>,
        ev: &mut ClickEvent<'_>,
    ) -> Result<bool> {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(false);
        }
        let player = ev.player();
        let Some(session) = self.sessions.get_cloned(player) else {
            return Ok(false);
        };
        if session.menu_type != ev.menu_type() {
            return Ok(false);
        }
        ev.cancel();
        let slot = ev.slot();
        if slot < 0 {
            return Ok(true);
        }
        let slot_u32 = slot as u32;

        match session.data.screen {
            HomesScreen::List { page, slot_homes } => {
                if slot_u32 >= session.data.top_size {
                    return Ok(true);
                }
                if slot_u32 == 8 {
                    abi_support::menu::defer_close_menu(player);
                    return Ok(true);
                }
                if slot_u32 == 5 {
                    abi_support::menu::defer_close_menu(player);
                    let dest = state
                        .sessions
                        .get(&player.to_u128())
                        .and_then(|s| s.death_location.clone());
                    if let Some(loc) = dest {
                        let _ = teleport_with_back(state, player, &loc);
                    } else {
                        let _ = Player::new(player)
                            .send(Text::legacy("&cNo death location recorded."));
                    }
                    return Ok(true);
                }
                if slot_u32 == 6 {
                    abi_support::menu::defer_close_menu(player);
                    let dest = state
                        .sessions
                        .get(&player.to_u128())
                        .and_then(|s| s.back_location.clone());
                    if let Some(loc) = dest {
                        let _ = teleport_with_back(state, player, &loc);
                    } else {
                        let _ = Player::new(player)
                            .send(Text::legacy("&cNo previous location saved."));
                    }
                    return Ok(true);
                }
                let bottom_row = session.data.top_size.saturating_sub(9);
                if slot_u32 == bottom_row + 3 && page > 0 {
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = st.homes_gui.open_list(&st, pctx, player, page - 1);
                        Ok(())
                    });
                    return Ok(true);
                }
                if slot_u32 == bottom_row + 5 {
                    let st = Arc::clone(state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = st.homes_gui.open_list(&st, pctx, player, page + 1);
                        Ok(())
                    });
                    return Ok(true);
                }
                if let Some(home_name) = slot_homes.get(&slot_u32) {
                    let is_right = ev.button() == 1;
                    if is_right {
                        let st = Arc::clone(state);
                        let hn = home_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.homes_gui.open_edit(&st, pctx, player, &hn, false);
                            Ok(())
                        });
                    } else {
                        abi_support::menu::defer_close_menu(player);
                        let uuid_str = format_uuid(player);
                        if let Ok(Some(rec)) = state.storage.get_user_by_uuid(&uuid_str) {
                            let homes = rec.homes_map();
                            if let Some((_, loc)) = homes
                                .iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case(home_name))
                            {
                                match teleport_with_back(state, player, loc) {
                                    Ok(()) => {
                                        let _ = state.ext_storage.record_visit(&uuid_str, home_name);
                                        let _ = Player::new(player).send(Text::legacy(&format!(
                                            "&aTeleported to home &6{home_name}&a."
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = Player::new(player)
                                            .send(Text::legacy(&format!("&cTeleport failed: {e}")));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            HomesScreen::Edit {
                home_name,
                confirm_delete,
            } => {
                let uuid_str = format_uuid(player);
                if slot_u32 >= session.data.top_size {
                    // Bottom inventory click: change home icon from clicked item!
                    if let Ok(clicked) = ctx.player(player).menu_slot(slot_u32)
                        && !clicked.is_empty()
                        && let Ok(key) = clicked.kind()
                        && let Ok(mat_id) = key.name()
                    {
                        let mat = mat_id
                            .strip_prefix("minecraft:")
                            .unwrap_or(&mat_id)
                            .to_ascii_uppercase();
                        let _ = state.ext_storage.set_icon(&uuid_str, &home_name, &mat);
                        let _ = Player::new(player).send(Text::legacy(&format!(
                            "&aHome &6{home_name}&a icon set to &e{mat}&a."
                        )));
                        let st = Arc::clone(state);
                        let hn = home_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.homes_gui.open_edit(&st, pctx, player, &hn, false);
                            Ok(())
                        });
                    }
                    return Ok(true);
                }

                match slot_u32 {
                    11 => {
                        self.desc_prompts
                            .lock()
                            .insert(PlayerKey::from(player), home_name.clone());
                        abi_support::menu::defer_close_menu(player);
                        let _ = Player::new(player).send(Text::legacy(&format!(
                            "&eType a new description for home &6{home_name}&e in chat (or '&ccancel&e')."
                        )));
                    }
                    12 => {
                        let fav = state
                            .ext_storage
                            .toggle_favorite(&uuid_str, &home_name)
                            .unwrap_or(false);
                        let _ = Player::new(player).send(Text::legacy(&format!(
                            "&eHome &6{home_name} &efavorite: {}",
                            if fav { "&6★ ON" } else { "&7OFF" }
                        )));
                        let st = Arc::clone(state);
                        let hn = home_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.homes_gui.open_edit(&st, pctx, player, &hn, false);
                            Ok(())
                        });
                    }
                    14 => {
                        if let Some(loc) = player_location(player) {
                            let uname = Player::new(player)
                                .name()
                                .unwrap_or_else(|_| "Player".to_owned());
                            let _ = state.storage.set_home(&uuid_str, &uname, &home_name, &loc);
                            let _ = Player::new(player).send(Text::legacy(&format!(
                                "&aRelocated home &6{home_name}&a to your current location."
                            )));
                        }
                        let st = Arc::clone(state);
                        let hn = home_name.clone();
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.homes_gui.open_edit(&st, pctx, player, &hn, false);
                            Ok(())
                        });
                    }
                    16 => {
                        if !confirm_delete {
                            let st = Arc::clone(state);
                            let hn = home_name.clone();
                            abi_support::menu::defer_on_player(player, move |pctx| {
                                let _ = st.homes_gui.open_edit(&st, pctx, player, &hn, true);
                                Ok(())
                            });
                        } else {
                            abi_support::menu::defer_close_menu(player);
                            if let Ok((true, rem)) =
                                state.storage.delete_home(&uuid_str, &home_name)
                            {
                                let _ = state.ext_storage.delete_home(&uuid_str, &home_name);
                                if let Some(mut s) = state.sessions.get_mut(&player.to_u128()) {
                                    s.home_count = rem;
                                }
                                let _ = Player::new(player).send(Text::legacy(&format!(
                                    "&cDeleted home &6{home_name}&c."
                                )));
                            }
                        }
                    }
                    18 => {
                        let st = Arc::clone(state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = st.homes_gui.open_list(&st, pctx, player, 0);
                            Ok(())
                        });
                    }
                    _ => {}
                }
            }
        }
        Ok(true)
    }

    /// Guards inventory drag inside Homes GUI. Returns `true` if handled.
    pub fn on_drag(&self, ev: &mut DragEvent<'_>) -> bool {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return false;
        }
        if let Some(session) = self.sessions.get_cloned(ev.player())
            && session.menu_type == ev.menu_type()
        {
            LockedSlots::top(session.data.top_size).guard_drag(ev);
            return true;
        }
        false
    }

    /// Cleans up session on inventory close.
    pub fn on_close(&self, ev: &MenuEvent<'_>) {
        self.sessions.close_if_container(ev.player(), ev.container());
    }

    /// Intercepts chat message when a player is editing a home description.
    /// Returns `true` if consumed.
    pub fn on_chat(&self, state: &AdminState, ev: &mut PlayerTextEvent<'_>) -> bool {
        let player = ev.player();
        let Some(home_name) = self.desc_prompts.lock().remove(&PlayerKey::from(player)) else {
            return false;
        };
        ev.cancel();
        let input = ev.text().trim();
        if input.eq_ignore_ascii_case("cancel") {
            let _ = Player::new(player).send(Text::legacy("&eDescription edit cancelled."));
            return true;
        }
        let uuid_str = format_uuid(player);
        let desc = if input.eq_ignore_ascii_case("clear") {
            ""
        } else {
            input
        };
        let _ = state.ext_storage.set_description(&uuid_str, &home_name, desc);
        let _ = Player::new(player).send(Text::legacy(&format!(
            "&aUpdated description for home &6{home_name}&a."
        )));
        true
    }
}
