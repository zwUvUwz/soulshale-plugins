//! Interactive chest GUI menus (`world-list`, `world-editor`, `portal-list`) driven directly
//! by `gui.yml` and tracked safely via [`abi_support::OpenMenuTracker`].

use std::collections::HashMap;
use std::sync::Arc;

use soulshale_plugin::abi::Location;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Owner, Player, Uuid, World, event,
    scheduler,
};

use crate::WorldMgr;
use crate::config::{
    GuiConfig, MessagesConfig, SavedLocation, WorldConfig, WorldEnvironment, apply_placeholders,
    parse_formatted_text,
};
use crate::permissions::{
    PERM_ADMIN, PERM_CMD_RELOAD, PERM_CMD_SETSPAWN, PERM_CMD_TP, player_has_permission,
};
use crate::portals::PortalEntry;
use crate::state::WorldState;

const MENU_ID_WORLD_LIST: &str = "worldmgr_world_list";
const MENU_ID_WORLD_EDITOR: &str = "worldmgr_world_editor";
const MENU_ID_PORTAL_LIST: &str = "worldmgr_portal_list";

/// Active GUI view inside a player's `worldmgr` session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiView {
    /// Paginated list of all worlds (`world-list`).
    WorldList {
        /// Zero-based page index.
        page: usize,
    },
    /// Per-world settings editor (`world-editor`).
    WorldEditor {
        /// Target world name.
        world: String,
    },
    /// Paginated list of all portals (`portal-list`).
    PortalList {
        /// Zero-based page index.
        page: usize,
    },
}

/// Per-player session stored in [`abi_support::OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GuiSession {
    /// Active menu view.
    pub view: GuiView,
    /// Total inventory slots of the currently open top menu.
    pub size: u32,
    /// Mapping of clickable content slots -> world or portal name.
    pub slot_targets: HashMap<u32, String>,
}

/// Pure representation of one rendered menu slot (testable without a live server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedSlot {
    /// Slot index in the top chest inventory.
    pub slot: u32,
    /// Normalized Minecraft item id (e.g. `minecraft:grass_block`).
    pub material_id: String,
    /// Formatted raw display name string.
    pub name: String,
    /// Formatted raw lore strings.
    pub lore: Vec<String>,
}

/// Pure rendered view model of a menu before constructing live [`Menu`] + [`ItemStack`] handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedMenu {
    /// Menu session id (`worldmgr_world_list`, etc.).
    pub menu_id: &'static str,
    /// Minecraft menu type (`minecraft:generic_9x6`, `minecraft:generic_9x4`, ...).
    pub menu_type: String,
    /// Normalized chest slot count (9..=54, multiple of 9).
    pub size: u32,
    /// Raw formatted title string.
    pub title: String,
    /// Rendered slot items.
    pub slots: Vec<RenderedSlot>,
    /// Content slot -> world/portal identifier mapping.
    pub slot_targets: HashMap<u32, String>,
}

/// Outcome returned by pure click handling logic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiClickEffect {
    /// No action.
    None,
    /// Switch/refresh to a view.
    Open(GuiView),
    /// Close the inventory menu.
    Close,
    /// Teleport player to world name.
    TeleportWorld(String),
    /// Teleport player to portal name.
    TeleportPortal(String),
    /// Delete a portal by name (requires admin).
    DeletePortal(String),
    /// Reload all configs (requires reload permission).
    Reload,
    /// Toggle load/unload of a world.
    ToggleWorldLoad(String),
    /// Set world spawn to player's current position.
    SetWorldSpawn(String),
    /// Save world to disk.
    SaveWorld(String),
    /// World config updated in-place; refresh editor + apply live settings.
    UpdatedWorld {
        /// World name.
        world: String,
        /// Property display key.
        property: String,
        /// New formatted value string.
        value: String,
        /// Also sync difficulty to live world if loaded.
        sync_difficulty: bool,
    },
    /// Permission denied message.
    NoPermission,
}

/// Normalizes a Bukkit/YAML material string (e.g. `GRAY_STAINED_GLASS_PANE`) to a Vanilla item id.
#[must_use]
pub fn normalize_material_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "minecraft:stone".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains(':') {
        return lower;
    }
    format!("minecraft:{lower}")
}

/// Computes interior content slots (excluding the outer border when `border_enabled` is true).
#[must_use]
pub fn content_slots_for_size(size: u32, border_enabled: bool) -> Vec<u32> {
    let rows = (size / 9).clamp(1, 6);
    let mut slots = Vec::new();
    if border_enabled && rows >= 3 {
        for r in 1..(rows - 1) {
            for c in 1..8 {
                slots.push(r * 9 + c);
            }
        }
    } else {
        let usable_rows = rows.saturating_sub(1).max(1);
        for s in 0..(usable_rows * 9) {
            slots.push(s);
        }
    }
    slots
}

/// Normalizes chest size into `(rows, size, menu_type)`.
#[must_use]
pub fn normalize_chest_size(raw: u32) -> (u32, u32, String) {
    let rows = raw.div_ceil(9).clamp(1, 6);
    let size = rows * 9;
    (rows, size, format!("minecraft:generic_9x{rows}"))
}

/// Builds the pure [`RenderedMenu`] for `WorldList`.
#[must_use]
pub fn build_world_list_model(
    gui: &GuiConfig,
    messages: &MessagesConfig,
    worlds: &[(String, WorldConfig, bool, usize)],
    page: usize,
) -> RenderedMenu {
    let cfg = &gui.world_list;
    let (_rows, size, menu_type) = normalize_chest_size(cfg.size);
    let content_slots = content_slots_for_size(size, cfg.border_filler.enabled);
    let per_page = content_slots.len().max(1);
    let total_pages = worlds.len().div_ceil(per_page).max(1);
    let page = page.min(total_pages.saturating_sub(1));

    let title = apply_placeholders(
        &cfg.title,
        &[
            ("page", &(page + 1).to_string()),
            ("pages", &total_pages.to_string()),
        ],
    );

    let mut slot_map: HashMap<u32, RenderedSlot> = HashMap::new();
    if cfg.border_filler.enabled {
        fill_border(&mut slot_map, size, &cfg.border_filler.material, &cfg.border_filler.name, &cfg.border_filler.lore);
    }

    let mut slot_targets = HashMap::new();
    let start = page * per_page;
    let slice = worlds.get(start..).unwrap_or(&[]);
    for (idx, (wname, wcfg, is_loaded, players)) in slice.iter().take(per_page).enumerate() {
        let slot = content_slots[idx];
        let icon_key = if !*is_loaded {
            "UNLOADED"
        } else {
            wcfg.environment.as_str()
        };
        let mat = cfg
            .icons
            .get(icon_key)
            .or_else(|| cfg.icons.get("NORMAL"))
            .map(String::as_str)
            .unwrap_or("GRASS_BLOCK");

        let status = if *is_loaded {
            messages.raw("general.status-loaded")
        } else {
            messages.raw("general.status-unloaded")
        };
        let pvp = if wcfg.pvp {
            messages.raw("general.on")
        } else {
            messages.raw("general.off")
        };
        let limit_str = if wcfg.player_limit < 0 {
            messages.raw("general.unlimited").to_owned()
        } else {
            wcfg.player_limit.to_string()
        };
        let players_str = players.to_string();
        let display = wcfg.display_name.as_deref().unwrap_or(wname.as_str());
        let pairs = [
            ("world", display),
            ("name", wname.as_str()),
            ("status", status),
            ("environment", wcfg.environment.as_str()),
            ("difficulty", wcfg.difficulty.as_str()),
            ("gamemode", wcfg.gamemode.as_str()),
            ("pvp", pvp),
            ("players", players_str.as_str()),
            ("limit", limit_str.as_str()),
        ];

        let item_name = apply_placeholders(&cfg.world_item.name, &pairs);
        let item_lore = cfg
            .world_item
            .lore
            .iter()
            .map(|l| apply_placeholders(l, &pairs))
            .collect();
        slot_map.insert(
            slot,
            RenderedSlot {
                slot,
                material_id: normalize_material_id(mat),
                name: item_name,
                lore: item_lore,
            },
        );
        slot_targets.insert(slot, wname.clone());
    }

    for (key, btn) in &cfg.buttons {
        if btn.slot >= size {
            continue;
        }
        if key == "prev-page" && page == 0 {
            continue;
        }
        if key == "next-page" && page + 1 >= total_pages {
            continue;
        }
        slot_map.insert(
            btn.slot,
            RenderedSlot {
                slot: btn.slot,
                material_id: normalize_material_id(&btn.material),
                name: btn.name.clone(),
                lore: btn.lore.clone(),
            },
        );
    }

    let mut slots: Vec<RenderedSlot> = slot_map.into_values().collect();
    slots.sort_by_key(|s| s.slot);
    RenderedMenu {
        menu_id: MENU_ID_WORLD_LIST,
        menu_type,
        size,
        title,
        slots,
        slot_targets,
    }
}

/// Builds the pure [`RenderedMenu`] for `WorldEditor`.
#[must_use]
pub fn build_world_editor_model(
    gui: &GuiConfig,
    messages: &MessagesConfig,
    world_name: &str,
    wcfg: &WorldConfig,
    is_loaded: bool,
) -> RenderedMenu {
    let cfg = &gui.world_editor;
    let (_rows, size, menu_type) = normalize_chest_size(cfg.size);
    let title = apply_placeholders(&cfg.title, &[("world", world_name)]);

    let mut slot_map: HashMap<u32, RenderedSlot> = HashMap::new();
    if cfg.border_filler.enabled {
        fill_border(&mut slot_map, size, &cfg.border_filler.material, &cfg.border_filler.name, &cfg.border_filler.lore);
    }

    let on = messages.raw("general.on");
    let off = messages.raw("general.off");
    let bool_val = |b: bool| if b { on } else { off };

    for (key, item) in &cfg.items {
        if item.slot >= size {
            continue;
        }
        let (mat, val): (&str, &str) = match key.as_str() {
            "loaded" => (
                if is_loaded { &item.material_on } else { &item.material_off },
                bool_val(is_loaded),
            ),
            "difficulty" => (&item.material, wcfg.difficulty.as_str()),
            "gamemode" => (&item.material, wcfg.gamemode.as_str()),
            "pvp" => (
                if wcfg.pvp { &item.material_on } else { &item.material_off },
                bool_val(wcfg.pvp),
            ),
            "hunger" => (
                if wcfg.hunger { &item.material_on } else { &item.material_off },
                bool_val(wcfg.hunger),
            ),
            "health-regen" => (
                if wcfg.health_regen { &item.material_on } else { &item.material_off },
                bool_val(wcfg.health_regen),
            ),
            "form-ice" => (
                if wcfg.form_ice { &item.material_on } else { &item.material_off },
                bool_val(wcfg.form_ice),
            ),
            "form-snow" => (
                if wcfg.form_snow { &item.material_on } else { &item.material_off },
                bool_val(wcfg.form_snow),
            ),
            "keep-spawn-loaded" => (
                if wcfg.keep_spawn_loaded { &item.material_on } else { &item.material_off },
                bool_val(wcfg.keep_spawn_loaded),
            ),
            "remember-last-pos" => (
                if wcfg.remember_last_player_pos { &item.material_on } else { &item.material_off },
                bool_val(wcfg.remember_last_player_pos),
            ),
            _ => (&item.material, ""),
        };
        let pairs = [("world", world_name), ("value", val)];
        slot_map.insert(
            item.slot,
            RenderedSlot {
                slot: item.slot,
                material_id: normalize_material_id(mat),
                name: apply_placeholders(&item.name, &pairs),
                lore: item
                    .lore
                    .iter()
                    .map(|l| apply_placeholders(l, &pairs))
                    .collect(),
            },
        );
    }

    let mut slots: Vec<RenderedSlot> = slot_map.into_values().collect();
    slots.sort_by_key(|s| s.slot);
    RenderedMenu {
        menu_id: MENU_ID_WORLD_EDITOR,
        menu_type,
        size,
        title,
        slots,
        slot_targets: HashMap::new(),
    }
}

/// Builds the pure [`RenderedMenu`] for `PortalList`.
#[must_use]
pub fn build_portal_list_model(
    gui: &GuiConfig,
    portals: &[PortalEntry],
    page: usize,
) -> RenderedMenu {
    let cfg = &gui.portal_list;
    let (_rows, size, menu_type) = normalize_chest_size(cfg.size);
    let content_slots = content_slots_for_size(size, cfg.border_filler.enabled);
    let per_page = content_slots.len().max(1);
    let total_pages = portals.len().div_ceil(per_page).max(1);
    let page = page.min(total_pages.saturating_sub(1));

    let title = apply_placeholders(
        &cfg.title,
        &[
            ("page", &(page + 1).to_string()),
            ("pages", &total_pages.to_string()),
        ],
    );

    let mut slot_map: HashMap<u32, RenderedSlot> = HashMap::new();
    if cfg.border_filler.enabled {
        fill_border(&mut slot_map, size, &cfg.border_filler.material, &cfg.border_filler.name, &cfg.border_filler.lore);
    }

    let mut slot_targets = HashMap::new();
    let start = page * per_page;
    let slice = portals.get(start..).unwrap_or(&[]);
    for (idx, portal) in slice.iter().take(per_page).enumerate() {
        let slot = content_slots[idx];
        let xs = format!("{:.1}", portal.x);
        let ys = format!("{:.1}", portal.y);
        let zs = format!("{:.1}", portal.z);
        let pairs = [
            ("portal", portal.name.as_str()),
            ("world", portal.world.as_str()),
            ("x", xs.as_str()),
            ("y", ys.as_str()),
            ("z", zs.as_str()),
        ];
        slot_map.insert(
            slot,
            RenderedSlot {
                slot,
                material_id: normalize_material_id(&cfg.portal_item.material),
                name: apply_placeholders(&cfg.portal_item.name, &pairs),
                lore: cfg
                    .portal_item
                    .lore
                    .iter()
                    .map(|l| apply_placeholders(l, &pairs))
                    .collect(),
            },
        );
        slot_targets.insert(slot, portal.name.clone());
    }

    for (key, btn) in &cfg.buttons {
        if btn.slot >= size {
            continue;
        }
        if key == "prev-page" && page == 0 {
            continue;
        }
        if key == "next-page" && page + 1 >= total_pages {
            continue;
        }
        slot_map.insert(
            btn.slot,
            RenderedSlot {
                slot: btn.slot,
                material_id: normalize_material_id(&btn.material),
                name: btn.name.clone(),
                lore: btn.lore.clone(),
            },
        );
    }

    let mut slots: Vec<RenderedSlot> = slot_map.into_values().collect();
    slots.sort_by_key(|s| s.slot);
    RenderedMenu {
        menu_id: MENU_ID_PORTAL_LIST,
        menu_type,
        size,
        title,
        slots,
        slot_targets,
    }
}

fn fill_border(
    slot_map: &mut HashMap<u32, RenderedSlot>,
    size: u32,
    material: &str,
    name: &str,
    lore: &[String],
) {
    let rows = size / 9;
    let mat_id = normalize_material_id(material);
    for r in 0..rows {
        for c in 0..9 {
            let is_border = r == 0 || r + 1 == rows || c == 0 || c == 8;
            if is_border {
                let slot = r * 9 + c;
                slot_map.insert(
                    slot,
                    RenderedSlot {
                        slot,
                        material_id: mat_id.clone(),
                        name: name.to_owned(),
                        lore: lore.to_vec(),
                    },
                );
            }
        }
    }
}

/// Pure click dispatcher for all 3 menus.
pub fn dispatch_gui_click(
    state: &WorldState,
    session: &GuiSession,
    slot: u32,
    is_right: bool,
    is_admin: bool,
    can_reload: bool,
) -> GuiClickEffect {
    let gui = state.gui.read().clone();
    match &session.view {
        GuiView::WorldList { page } => {
            if let Some(target_world) = session.slot_targets.get(&slot) {
                if is_right {
                    if !is_admin {
                        return GuiClickEffect::NoPermission;
                    }
                    return GuiClickEffect::Open(GuiView::WorldEditor {
                        world: target_world.clone(),
                    });
                }
                return GuiClickEffect::TeleportWorld(target_world.clone());
            }
            for (key, btn) in &gui.world_list.buttons {
                if btn.slot == slot {
                    return match key.as_str() {
                        "prev-page" if *page > 0 => GuiClickEffect::Open(GuiView::WorldList {
                            page: page.saturating_sub(1),
                        }),
                        "next-page" => GuiClickEffect::Open(GuiView::WorldList { page: page + 1 }),
                        "portals" => GuiClickEffect::Open(GuiView::PortalList { page: 0 }),
                        "reload" => {
                            if can_reload || is_admin {
                                GuiClickEffect::Reload
                            } else {
                                GuiClickEffect::NoPermission
                            }
                        }
                        "close" => GuiClickEffect::Close,
                        _ => GuiClickEffect::None,
                    };
                }
            }
            GuiClickEffect::None
        }
        GuiView::WorldEditor { world } => {
            let matched = gui
                .world_editor
                .items
                .iter()
                .find(|(_, item)| item.slot == slot)
                .map(|(k, _)| k.clone());
            let Some(action) = matched else {
                return GuiClickEffect::None;
            };
            if action == "back" {
                return GuiClickEffect::Open(GuiView::WorldList { page: 0 });
            }
            if !is_admin {
                return GuiClickEffect::NoPermission;
            }
            match action.as_str() {
                "loaded" => GuiClickEffect::ToggleWorldLoad(world.clone()),
                "set-spawn" => GuiClickEffect::SetWorldSpawn(world.clone()),
                "save-world" => GuiClickEffect::SaveWorld(world.clone()),
                prop => {
                    let mut worlds = state.worlds.write();
                    let wcfg = worlds
                        .worlds
                        .entry(world.clone())
                        .or_default();
                    let (value_str, sync_diff) = match prop {
                        "difficulty" => {
                            wcfg.difficulty = wcfg.difficulty.next();
                            (wcfg.difficulty.as_str().to_owned(), true)
                        }
                        "gamemode" => {
                            wcfg.gamemode = wcfg.gamemode.next();
                            (wcfg.gamemode.as_str().to_owned(), false)
                        }
                        "pvp" => {
                            wcfg.pvp = !wcfg.pvp;
                            (wcfg.pvp.to_string(), false)
                        }
                        "hunger" => {
                            wcfg.hunger = !wcfg.hunger;
                            (wcfg.hunger.to_string(), false)
                        }
                        "health-regen" => {
                            wcfg.health_regen = !wcfg.health_regen;
                            (wcfg.health_regen.to_string(), false)
                        }
                        "form-ice" => {
                            wcfg.form_ice = !wcfg.form_ice;
                            (wcfg.form_ice.to_string(), false)
                        }
                        "form-snow" => {
                            wcfg.form_snow = !wcfg.form_snow;
                            (wcfg.form_snow.to_string(), false)
                        }
                        "keep-spawn-loaded" => {
                            wcfg.keep_spawn_loaded = !wcfg.keep_spawn_loaded;
                            (wcfg.keep_spawn_loaded.to_string(), false)
                        }
                        "remember-last-pos" => {
                            wcfg.remember_last_player_pos = !wcfg.remember_last_player_pos;
                            (wcfg.remember_last_player_pos.to_string(), false)
                        }
                        _ => return GuiClickEffect::None,
                    };
                    drop(worlds);
                    let _ = state.save_worlds();
                    GuiClickEffect::UpdatedWorld {
                        world: world.clone(),
                        property: prop.to_owned(),
                        value: value_str,
                        sync_difficulty: sync_diff,
                    }
                }
            }
        }
        GuiView::PortalList { page } => {
            if let Some(portal_name) = session.slot_targets.get(&slot) {
                if is_right {
                    if !is_admin {
                        return GuiClickEffect::NoPermission;
                    }
                    return GuiClickEffect::DeletePortal(portal_name.clone());
                }
                return GuiClickEffect::TeleportPortal(portal_name.clone());
            }
            for (key, btn) in &gui.portal_list.buttons {
                if btn.slot == slot {
                    return match key.as_str() {
                        "prev-page" if *page > 0 => GuiClickEffect::Open(GuiView::PortalList {
                            page: page.saturating_sub(1),
                        }),
                        "next-page" => GuiClickEffect::Open(GuiView::PortalList { page: page + 1 }),
                        "back" => GuiClickEffect::Open(GuiView::WorldList { page: 0 }),
                        "close" => GuiClickEffect::Close,
                        _ => GuiClickEffect::None,
                    };
                }
            }
            GuiClickEffect::None
        }
    }
}

/// Converts a pure [`RenderedMenu`] into a live Soulshale [`Menu`].
fn materialize_menu(model: &RenderedMenu) -> Result<Menu> {
    let rows = (model.size / 9).clamp(1, 6);
    let mut menu = Menu::chest(rows, parse_formatted_text(&model.title));
    for item in &model.slots {
        let stack = ItemStack::of(&item.material_id, 1)
            .or_else(|_| ItemStack::of("minecraft:stone", 1))?;
        let mut meta = ItemMeta::new().name(parse_formatted_text(&item.name));
        if !item.lore.is_empty() {
            meta = meta.lore(item.lore.iter().map(|l| parse_formatted_text(l)));
        }
        let stack = stack.with(&meta)?;
        menu = menu.set(item.slot, stack);
    }
    Ok(menu)
}

/// Opens a GUI view for `player` using the current owner `ctx`.
pub fn open_view(state: &Arc<WorldState>, ctx: &Ctx<'_>, player: Uuid, view: GuiView) -> Result<()> {
    state.sync_loaded_worlds();
    let gui_cfg = state.gui.read().clone();
    let msgs = state.messages.read().clone();

    let model = match &view {
        GuiView::WorldList { page } => {
            let counts = state.online_counts_by_world();
            let snapshot = state.worlds_snapshot();
            let worlds_data: Vec<(String, WorldConfig, bool, usize)> = state
                .all_world_names()
                .into_iter()
                .map(|name| {
                    let cfg = snapshot.get(&name).cloned().unwrap_or_default();
                    let loaded = state.is_world_loaded(&name);
                    let count = counts.get(&name.to_ascii_lowercase()).copied().unwrap_or(0);
                    (name, cfg, loaded, count)
                })
                .collect();
            build_world_list_model(&gui_cfg, &msgs, &worlds_data, *page)
        }
        GuiView::WorldEditor { world } => {
            let wcfg = state
                .get_world_config(world)
                .map(|(_, c)| c)
                .unwrap_or_default();
            let loaded = state.is_world_loaded(world);
            build_world_editor_model(&gui_cfg, &msgs, world, &wcfg, loaded)
        }
        GuiView::PortalList { page } => {
            let portals = state.portals_snapshot();
            build_portal_list_model(&gui_cfg, &portals, *page)
        }
    };

    let menu = materialize_menu(&model)?;
    let container_id = ctx.player(player).open(&menu)?;
    let session = GuiSession {
        view,
        size: model.size,
        slot_targets: model.slot_targets,
    };
    state
        .gui_menus
        .open(player, container_id, model.menu_id, model.menu_type, session);
    Ok(())
}

/// Subscribes to inventory click/drag/close events for `worldmgr` chest menus.
pub fn register_gui_events(load: &mut Load<WorldMgr, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.state.gui_menus.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.state.gui_menus.get_cloned(player).map(|s| s.data) else {
            return Ok(());
        };
        LockedSlots::top(session.size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.size {
            return Ok(());
        }

        let slot = e.slot() as u32;
        let is_right = e.button() == 1;
        let is_admin = player_has_permission(player, PERM_ADMIN);
        let can_reload = player_has_permission(player, PERM_CMD_RELOAD);

        let effect = dispatch_gui_click(&plugin.state, &session, slot, is_right, is_admin, can_reload);
        let p = Player::new(player);

        match effect {
            GuiClickEffect::None => {}
            GuiClickEffect::NoPermission => {
                let msg = plugin.state.messages.read().prefixed("general.no-permission", &[]);
                let _ = p.send(msg);
            }
            GuiClickEffect::Open(next_view) => {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    let _ = open_view(&st, pctx, player, next_view);
                    Ok(())
                });
            }
            GuiClickEffect::Close => {
                plugin.state.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
            }
            GuiClickEffect::Reload => {
                match plugin.state.reload() {
                    Ok(()) => {
                        let msg = plugin.state.messages.read().prefixed("general.reloaded", &[]);
                        let _ = p.send(msg);
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_view(&st, pctx, player, GuiView::WorldList { page: 0 });
                            Ok(())
                        });
                    }
                    Err(err) => {
                        let _ = p.send(parse_formatted_text(&format!("&cReload failed: {err}")));
                    }
                }
            }
            GuiClickEffect::TeleportWorld(world_name) => {
                if !player_has_permission(player, PERM_CMD_TP) {
                    let msg = plugin.state.messages.read().prefixed("general.no-permission", &[]);
                    let _ = p.send(msg);
                    return Ok(());
                }
                plugin.state.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
                crate::commands::teleport_player_to_target(&plugin.state, player, &world_name, None);
            }
            GuiClickEffect::TeleportPortal(portal_name) => {
                if !player_has_permission(player, &crate::permissions::portal_use_perm(&portal_name))
                {
                    let msg = plugin
                        .state
                        .messages
                        .read()
                        .prefixed("portal.use-denied", &[("portal", &portal_name)]);
                    let _ = p.send(msg);
                    return Ok(());
                }
                plugin.state.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
                crate::commands::teleport_player_to_target(&plugin.state, player, &portal_name, None);
            }
            GuiClickEffect::DeletePortal(portal_name) => {
                if plugin.state.portals.write().remove(&portal_name).is_some() {
                    let _ = plugin.state.save_portals();
                    let msg = plugin
                        .state
                        .messages
                        .read()
                        .prefixed("portal.deleted", &[("portal", &portal_name)]);
                    let _ = p.send(msg);
                }
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    let _ = open_view(&st, pctx, player, GuiView::PortalList { page: 0 });
                    Ok(())
                });
            }
            GuiClickEffect::ToggleWorldLoad(world_name) => {
                if plugin.state.is_world_loaded(&world_name) {
                    crate::commands::unload_world_by_name(&plugin.state, &world_name, Some(player));
                } else {
                    crate::commands::load_world_by_name(&plugin.state, &world_name, Some(player));
                }
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    let _ = open_view(&st, pctx, player, GuiView::WorldEditor { world: world_name });
                    Ok(())
                });
            }
            GuiClickEffect::SetWorldSpawn(world_name) => {
                if !player_has_permission(player, PERM_CMD_SETSPAWN) {
                    let msg = plugin.state.messages.read().prefixed("general.no-permission", &[]);
                    let _ = p.send(msg);
                    return Ok(());
                }
                if let Ok(loc) = ctx.player(player).location() {
                    let saved = SavedLocation::new(
                        Some(world_name.clone()),
                        loc.pos.x,
                        loc.pos.y,
                        loc.pos.z,
                        loc.yaw,
                        loc.pitch,
                    );
                    if let Some(cfg) = plugin.state.worlds.write().worlds.get_mut(&world_name) {
                        cfg.spawn = Some(saved);
                    }
                    let _ = plugin.state.save_worlds();
                    if let Some(handle) = plugin.state.find_loaded_handle(&world_name) {
                        let target_loc = Location {
                            world: handle,
                            pos: loc.pos,
                            yaw: loc.yaw,
                            pitch: loc.pitch,
                        };
                        let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
                            wctx.world(handle).set_spawn_point(&target_loc)
                        });
                    }
                    let msg = plugin
                        .state
                        .messages
                        .read()
                        .prefixed("world.spawn-set", &[("world", &world_name)]);
                    let _ = p.send(msg);
                }
            }
            GuiClickEffect::SaveWorld(world_name) => {
                if let Some(handle) = plugin.state.find_loaded_handle(&world_name) {
                    let st = Arc::clone(&plugin.state);
                    let wn = world_name.clone();
                    let _ = scheduler::run_on(Owner::Exclusive, 0, move |ectx| {
                        let _ = soulshale_plugin::raw::worlds::save_now(ectx, handle, true);
                        let msg = st
                            .messages
                            .read()
                            .prefixed("world.saved", &[("world", &wn)]);
                        let _ = Player::new(player).send(msg);
                        Ok(())
                    });
                } else {
                    let msg = plugin
                        .state
                        .messages
                        .read()
                        .prefixed("general.world-not-loaded", &[("world", &world_name)]);
                    let _ = p.send(msg);
                }
            }
            GuiClickEffect::UpdatedWorld {
                world,
                property,
                value,
                sync_difficulty,
            } => {
                if sync_difficulty
                    && let Some((_, wcfg)) = plugin.state.get_world_config(&world)
                    && let Some(handle) = plugin.state.find_loaded_handle(&world)
                {
                    let diff_abi = wcfg.difficulty.to_abi();
                    let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
                        wctx.world(handle).set_difficulty(diff_abi)
                    });
                }
                let msg = plugin.state.messages.read().prefixed(
                    "world.property-updated",
                    &[("property", &property), ("world", &world), ("value", &value)],
                );
                let _ = p.send(msg);
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    let _ = open_view(&st, pctx, player, GuiView::WorldEditor { world });
                    Ok(())
                });
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if let Some(session) = plugin.state.gui_menus.get_cloned(e.player())
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.size).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        plugin
            .state
            .gui_menus
            .close_if_container(e.player(), e.container());
        Ok(())
    })?;

    Ok(())
}

/// Helper to create a default [`WorldConfig`] for a given environment.
#[must_use]
pub fn default_world_config_for(env: WorldEnvironment) -> WorldConfig {
    WorldConfig {
        environment: env,
        ..WorldConfig::default()
    }
}

/// Ensures a loaded world handle's info is synced cleanly.
pub fn sync_world_exists(name: &str) -> bool {
    World::find(name).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{WorldDifficulty, WorldGameMode};

    #[test]
    fn builds_world_list_editor_and_portal_list_guis_and_handles_clicks() {
        let dir = std::env::temp_dir().join(format!("worldmgr_gui_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = WorldState::load_from_exact_dir(&dir);

        let w1 = WorldConfig::default();
        let mut w2 = WorldConfig {
            loaded: false,
            environment: WorldEnvironment::Nether,
            difficulty: WorldDifficulty::Hard,
            gamemode: WorldGameMode::Adventure,
            pvp: false,
            ..WorldConfig::default()
        };
        w2.player_limit = 20;
        state.worlds.write().worlds.insert("world".to_owned(), w1.clone());
        state.worlds.write().worlds.insert("world_nether".to_owned(), w2.clone());
        state.portals.write().insert(PortalEntry::new(
            "nether_gate",
            "world_nether",
            0.0,
            64.0,
            0.0,
            0.0,
            0.0,
            None,
        ));

        let gui_cfg = state.gui.read().clone();
        let msgs = state.messages.read().clone();
        let worlds_data = vec![
            ("world".to_owned(), w1.clone(), true, 3),
            ("world_nether".to_owned(), w2.clone(), false, 0),
        ];

        let list_model = build_world_list_model(&gui_cfg, &msgs, &worlds_data, 0);
        assert_eq!(list_model.size, 54);
        assert_eq!(list_model.menu_type, "minecraft:generic_9x6");
        assert_eq!(list_model.slot_targets.get(&10).map(String::as_str), Some("world"));
        assert_eq!(list_model.slot_targets.get(&11).map(String::as_str), Some("world_nether"));
        let w2_slot = list_model.slots.iter().find(|s| s.slot == 11).expect("slot 11");
        assert_eq!(w2_slot.material_id, "minecraft:gray_dye");

        let list_session = GuiSession {
            view: GuiView::WorldList { page: 0 },
            size: list_model.size,
            slot_targets: list_model.slot_targets.clone(),
        };
        assert_eq!(
            dispatch_gui_click(&state, &list_session, 10, false, false, false),
            GuiClickEffect::TeleportWorld("world".to_owned())
        );
        assert_eq!(
            dispatch_gui_click(&state, &list_session, 10, true, false, false),
            GuiClickEffect::NoPermission
        );
        assert_eq!(
            dispatch_gui_click(&state, &list_session, 10, true, true, false),
            GuiClickEffect::Open(GuiView::WorldEditor {
                world: "world".to_owned()
            })
        );
        assert_eq!(
            dispatch_gui_click(&state, &list_session, 48, false, false, false),
            GuiClickEffect::Open(GuiView::PortalList { page: 0 })
        );

        let editor_model = build_world_editor_model(&gui_cfg, &msgs, "world", &w1, true);
        assert_eq!(editor_model.size, 36);
        let editor_session = GuiSession {
            view: GuiView::WorldEditor {
                world: "world".to_owned(),
            },
            size: editor_model.size,
            slot_targets: HashMap::new(),
        };
        // Toggle PvP at slot 13
        let pvp_eff = dispatch_gui_click(&state, &editor_session, 13, false, true, false);
        assert!(matches!(pvp_eff, GuiClickEffect::UpdatedWorld { property, .. } if property == "pvp"));
        assert!(!state.worlds.read().worlds.get("world").expect("world").pvp);

        // Portal list
        let portals = state.portals_snapshot();
        let portal_model = build_portal_list_model(&gui_cfg, &portals, 0);
        assert_eq!(portal_model.slot_targets.get(&10).map(String::as_str), Some("nether_gate"));
        let portal_session = GuiSession {
            view: GuiView::PortalList { page: 0 },
            size: portal_model.size,
            slot_targets: portal_model.slot_targets,
        };
        assert_eq!(
            dispatch_gui_click(&state, &portal_session, 10, false, false, false),
            GuiClickEffect::TeleportPortal("nether_gate".to_owned())
        );
        assert_eq!(
            dispatch_gui_click(&state, &portal_session, 10, true, true, false),
            GuiClickEffect::DeletePortal("nether_gate".to_owned())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
