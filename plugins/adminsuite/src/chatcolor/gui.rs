//! Interactive Chest GUI built from `gui.yml` via `abi_support::menu::OpenMenuTracker`,
//! plus `PlayerChat`, `PlayerJoin`, `PlayerLeave`, and inventory event handlers.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ItemMeta, ItemStack, LockedSlots, Menu, Player, Uuid, event};
use uuid::Uuid as StdUuid;

use crate::chatcolor::color::{
    Rgb, apply_color_string, extract_modifiers, format_modifiers_code, is_valid_modifier_char,
    parse_color_expression, parse_color_name_or_code, to_text,
};
use crate::chatcolor::config::{GuiItemDef, LoadedBundle};
use crate::chatcolor::placeholders::{
    HostPermissionChecker, PermissionChecker, PlaceholderState, has_color_perm,
    has_custom_color_perm, has_hex_perm, has_modifier_perm, resolve_effective_color_raw,
};
use crate::chatcolor::storage::PlayerStore;

/// Action bound to a GUI slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotAction {
    /// Select a standard color (`0`..`f`), `"default"`, or a custom color (`%name`).
    Color(String),
    /// Toggle a formatting modifier (`k`, `l`, `m`, `n`, `o`).
    Modifier(char),
    /// Open another named inventory from `gui.yml`.
    OpenInventory(String),
    /// Toggle personal chat color pause state.
    TogglePause,
}

/// Per-player open GUI session state stored inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct ChatColorMenuSession {
    /// Active inventory name from `gui.yml` (e.g. `"main"`, `"custom"`).
    pub inventory_name: String,
    /// Inventory size (rows * 9).
    pub menu_size: u32,
    /// Slot -> bound action mapping.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Shared concurrent runtime state for `chatcolor`.
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory.
    pub data_dir: PathBuf,
    /// Hot-reloadable configuration bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent YAML player store.
    pub store: Arc<PlayerStore>,
    /// Active open GUI sessions per player.
    pub sessions: OpenMenuTracker<ChatColorMenuSession>,
    /// Shared placeholder state.
    pub placeholder_state: Arc<PlaceholderState>,
    /// Players whose chat color is currently paused.
    pub paused: RwLock<HashSet<StdUuid>>,
}

impl RuntimeState {
    /// Returns a snapshot of the active [`LoadedBundle`].
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads all 5 ChatColor2 YAML files and updates defaults in the store & placeholders.
    pub fn reload(&self) -> crate::chatcolor::error::ChatColorResult<Arc<LoadedBundle>> {
        let dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&dir)?);
        self.store.update_defaults(
            fresh.config.settings.default_color.clone(),
            fresh.config.default.code,
        );
        self.store.preload_all();
        *self.bundle.write() = Arc::clone(&fresh);
        *self.placeholder_state.bundle.write() = Arc::clone(&fresh);
        Ok(fresh)
    }

    /// Toggles pause state for `uuid`, returning `true` if now paused.
    pub fn toggle_pause(&self, uuid: StdUuid) -> bool {
        let mut set = self.paused.write();
        if set.contains(&uuid) {
            set.remove(&uuid);
            false
        } else {
            set.insert(uuid);
            true
        }
    }

    /// Returns `true` if `uuid`'s chat color is currently paused.
    #[must_use]
    pub fn is_paused(&self, uuid: StdUuid) -> bool {
        self.paused.read().contains(&uuid)
    }
}

/// Opens a named inventory from `gui.yml` for `viewer`.
pub fn open_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    inv_name: &str,
) -> Result<()> {
    let bundle = state.bundle();
    let Some(inv_def) = bundle.gui.inventories.get(inv_name) else {
        let msg = bundle
            .messages
            .with_prefix(&bundle.messages.invalid_gui.replace("[name]", inv_name));
        let _ = Player::new(viewer).send(to_text(&msg));
        return Ok(());
    };

    let rows = inv_def.rows();
    let menu_size = rows * 9;
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
    let player_data = state.store.get(std_uuid);
    let perms = HostPermissionChecker::new(viewer);
    let active_mods = extract_modifiers(&player_data.color);
    let viewer_name = Player::new(viewer)
        .name()
        .ok()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Player".to_owned());
    let is_paused = state.is_paused(std_uuid);

    let title_str = resolve_custom_color_prefix(&bundle, &inv_def.title);
    let mut menu = Menu::chest(rows, to_text(&title_str));
    let mut slot_actions: HashMap<u32, SlotAction> = HashMap::new();

    // 1. Pre-fill empty slots if configured.
    if inv_def.fill_empty_slots
        && let Some(filler) = make_item(&bundle.gui.config.filler_item_material, " ", &[])
    {
        for slot in 0..menu_size {
            if let Ok(copy) = filler.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }

    // 2. Place configured items (respecting STATIC vs DYNAMIC layout).
    if inv_def.is_dynamic() {
        let mut cursor: u32 = 0;
        for (&slot, item_def) in &inv_def.items {
            if slot >= menu_size {
                continue;
            }
            if item_def.item_type.eq_ignore_ascii_case("FILLER") {
                if let Some(filler) = make_item(&bundle.gui.config.filler_item_material, " ", &[]) {
                    menu = menu.set(slot, filler);
                }
                continue;
            }
            if let Some((stack, action)) = build_gui_item(
                &bundle,
                item_def,
                &player_data.color,
                &active_mods,
                &viewer_name,
                &perms,
            ) {
                let target_slot = if item_def.item_type.eq_ignore_ascii_case("INVENTORY") {
                    slot
                } else {
                    while cursor < menu_size
                        && (inv_def
                            .items
                            .get(&cursor)
                            .is_some_and(|i| !i.item_type.eq_ignore_ascii_case("COLOUR"))
                            || slot_actions.contains_key(&cursor))
                    {
                        cursor += 1;
                    }
                    if cursor < menu_size {
                        let s = cursor;
                        cursor += 1;
                        s
                    } else {
                        slot
                    }
                };
                menu = menu.set(target_slot, stack);
                if let Some(act) = action {
                    slot_actions.insert(target_slot, act);
                }
            }
        }
    } else {
        for (&slot, item_def) in &inv_def.items {
            if slot >= menu_size {
                continue;
            }
            if let Some((stack, action)) = build_gui_item(
                &bundle,
                item_def,
                &player_data.color,
                &active_mods,
                &viewer_name,
                &perms,
            ) {
                menu = menu.set(slot, stack);
                if let Some(act) = action {
                    slot_actions.insert(slot, act);
                }
            }
        }
    }

    // 3. Place quick Pause/Resume and Reset buttons in free last-row slots
    //    without ever overwriting items defined in `gui.yml`.
    let last_row_start = (rows.saturating_sub(1)) * 9;
    let pause_prefs = [
        menu_size.saturating_sub(2),
        menu_size.saturating_sub(3),
        last_row_start.saturating_add(1),
    ];
    if let Some(pause_slot) =
        find_free_last_row_slot(inv_def, &slot_actions, last_row_start, menu_size, &pause_prefs)
    {
        let (mat, name, lore) = if is_paused {
            (
                "GRAY_DYE",
                "&eMàu chat: &cĐang tạm dừng",
                vec!["&7Nhấn để bật lại màu chat."],
            )
        } else {
            (
                "LIME_DYE",
                "&eMàu chat: &aĐang bật",
                vec!["&7Nhấn để tạm dừng màu chat."],
            )
        };
        let lore_owned: Vec<String> = lore.into_iter().map(str::to_owned).collect();
        if let Some(stack) = make_item(mat, name, &lore_owned) {
            menu = menu.set(pause_slot, stack);
            slot_actions.insert(pause_slot, SlotAction::TogglePause);
        }
    }

    let reset_prefs = [
        menu_size.saturating_sub(1),
        menu_size.saturating_sub(3),
        menu_size.saturating_sub(4),
    ];
    if let Some(reset_slot) =
        find_free_last_row_slot(inv_def, &slot_actions, last_row_start, menu_size, &reset_prefs)
    {
        let lore_owned = vec!["&7Nhấn để đưa màu chat về mặc định.".to_owned()];
        if let Some(stack) = make_item("BARRIER", "&cĐặt lại mặc định", &lore_owned) {
            menu = menu.set(reset_slot, stack);
            slot_actions.insert(reset_slot, SlotAction::Color("default".to_owned()));
        }
    }

    let menu_type = format!("minecraft:generic_9x{rows}");
    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        inv_name,
        menu_type,
        ChatColorMenuSession {
            inventory_name: inv_name.to_owned(),
            menu_size,
            slot_actions,
        },
    );
    Ok(())
}

/// Expands a leading ChatColor2 `%<custom-color>` prefix (with or without a closing `%`),
/// e.g. `%iceColor Picker GUI`, `%hotHex Colors`, or `%vibrant-rainbow-gradientCustom Colors`.
pub fn resolve_custom_color_prefix(bundle: &LoadedBundle, raw: &str) -> String {
    if !raw.starts_with('%') {
        return raw.to_owned();
    }
    let rest = &raw[1..];
    let mut best: Option<(&str, &str)> = None;
    for (name, color_val) in &bundle.custom_colors {
        if rest.len() >= name.len()
            && rest[..name.len()].eq_ignore_ascii_case(name)
            && best.is_none_or(|(prev, _)| name.len() > prev.len())
        {
            best = Some((name.as_str(), color_val.as_str()));
        }
    }
    if let Some((name, color_val)) = best {
        let after = &rest[name.len()..];
        let body = after.strip_prefix('%').unwrap_or(after);
        return apply_color_string(body, color_val);
    }
    raw.to_owned()
}

fn find_free_last_row_slot(
    inv_def: &crate::chatcolor::config::GuiInventoryDef,
    slot_actions: &HashMap<u32, SlotAction>,
    last_row_start: u32,
    menu_size: u32,
    preferred: &[u32],
) -> Option<u32> {
    for &slot in preferred {
        if slot >= last_row_start
            && slot < menu_size
            && !slot_actions.contains_key(&slot)
            && !inv_def.items.contains_key(&slot)
        {
            return Some(slot);
        }
    }
    (last_row_start..menu_size)
        .rev()
        .find(|s| !slot_actions.contains_key(s) && !inv_def.items.contains_key(s))
}

/// Parses a 24-bit hex color string (`#RRGGBB`, `&#RRGGBB`, or 6-digit `RRGGBB`) from GUI config
/// or click action data without matching single-character legacy color codes.
#[must_use]
pub fn parse_gui_hex_color(raw: &str) -> Option<Rgb> {
    let trimmed = raw
        .trim()
        .trim_start_matches('&')
        .trim_start_matches('§');
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Rgb::parse_token(trimmed);
        }
        return None;
    }
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Rgb::parse_token(trimmed);
    }
    None
}

fn format_preview_line(viewer_name: &str, effective_color: &str) -> String {
    let sample = format!("<{viewer_name}> Xin chào!");
    format!("&8Mẫu: {}", apply_color_string(&sample, effective_color))
}

fn build_gui_item(
    bundle: &LoadedBundle,
    def: &GuiItemDef,
    current_color: &str,
    active_mods: &[char],
    viewer_name: &str,
    perms: &dyn PermissionChecker,
) -> Option<(ItemStack, Option<SlotAction>)> {
    let gui_cfg = &bundle.gui.config;
    let kind = def.item_type.trim().to_ascii_uppercase();
    match kind.as_str() {
        "FILLER" => {
            let stack = make_item(&gui_cfg.filler_item_material, " ", &[])?;
            Some((stack, None))
        }
        "INVENTORY" => {
            let mat = def.material.as_deref().unwrap_or("BOOK");
            let name = def.name.as_deref().unwrap_or(&def.data);
            let stack = make_item(mat, name, &def.lore)?;
            Some((stack, Some(SlotAction::OpenInventory(def.data.clone()))))
        }
        "MODIFIER" => {
            let mod_ch = def
                .data
                .chars()
                .next()
                .map(|c| c.to_ascii_lowercase())
                .filter(|&c| is_valid_modifier_char(c))?;
            let allowed = has_modifier_perm(perms, mod_ch);
            let active = active_mods.contains(&mod_ch);
            let display_name = def
                .name
                .clone()
                .unwrap_or_else(|| format!("&f&{mod_ch}{}", bundle.messages.modifier_name(mod_ch)));
            let mut lore = def.lore.clone();
            let (mat, extra_lore) = if !allowed {
                let m = if gui_cfg.no_permission_item.material.eq_ignore_ascii_case("COPY") {
                    def.material
                        .as_deref()
                        .unwrap_or(&gui_cfg.modifier.unselected_material)
                } else {
                    &gui_cfg.no_permission_item.material
                };
                let extra = if def.no_permission_lore.is_empty() {
                    &gui_cfg.no_permission_item.lore
                } else {
                    &def.no_permission_lore
                };
                (m, extra.as_slice())
            } else {
                let status = if active {
                    &gui_cfg.modifier.selected_text
                } else {
                    &gui_cfg.modifier.unselected_text
                };
                lore.push(status.clone());
                let m = if active {
                    gui_cfg.modifier.selected_material.as_str()
                } else {
                    gui_cfg.modifier.unselected_material.as_str()
                };
                (m, &[][..])
            };
            lore.extend(extra_lore.iter().cloned());
            let stack = make_item(mat, &display_name, &lore)?;
            Some((stack, Some(SlotAction::Modifier(mod_ch))))
        }
        "COLOUR" | "COLOR" => {
            let data = def.data.trim();
            if data.eq_ignore_ascii_case("default") {
                let def_color = &bundle.config.settings.default_color;
                let selected = current_color.trim().eq_ignore_ascii_case(def_color);
                let name = def
                    .name
                    .clone()
                    .unwrap_or_else(|| apply_color_string(&bundle.messages.default, def_color));
                let mut lore = def.lore.clone();
                lore.push(format_preview_line(viewer_name, def_color));
                lore.push(if selected {
                    gui_cfg.color.selected_text.clone()
                } else {
                    gui_cfg.color.unselected_text.clone()
                });
                let mat = def.material.as_deref().unwrap_or("WHITE_DYE");
                let stack = make_item(mat, &name, &lore)?;
                return Some((stack, Some(SlotAction::Color("default".to_owned()))));
            }
            if let Some(custom_name) = data.strip_prefix('%') {
                let allowed = has_custom_color_perm(perms, custom_name);
                let selected = current_color.trim().eq_ignore_ascii_case(data);
                let raw_val = bundle
                    .get_custom_color(custom_name)
                    .map(|(_, v)| v)
                    .unwrap_or("&f");
                let name = def
                    .name
                    .clone()
                    .unwrap_or_else(|| apply_color_string(custom_name, raw_val));
                let mut lore = def.lore.clone();
                lore.push(format_preview_line(viewer_name, raw_val));
                let mat = if !allowed {
                    if def.no_permission_lore.is_empty() {
                        lore.extend(gui_cfg.no_permission_item.lore.iter().cloned());
                    } else {
                        lore.extend(def.no_permission_lore.iter().cloned());
                    }
                    if gui_cfg.no_permission_item.material.eq_ignore_ascii_case("COPY") {
                        def.material.as_deref().unwrap_or("PAPER")
                    } else {
                        &gui_cfg.no_permission_item.material
                    }
                } else {
                    lore.push(if selected {
                        gui_cfg.color.selected_text.clone()
                    } else {
                        gui_cfg.color.unselected_text.clone()
                    });
                    def.material.as_deref().unwrap_or("PAPER")
                };
                let stack = make_item(mat, &name, &lore)?;
                return Some((stack, Some(SlotAction::Color(data.to_owned()))));
            }

            if let Some(rgb) = parse_gui_hex_color(data) {
                let allowed = has_hex_perm(perms);
                let selected = parse_color_expression(current_color).is_some_and(|(spec, _)| {
                    spec == crate::chatcolor::color::ColorSpec::Hex(rgb)
                });
                let hex_prefix = rgb.to_legacy_hex();
                let name = def
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("{hex_prefix}{}", rgb.to_hex().to_ascii_uppercase()));
                let preview_color = format!("{hex_prefix}{}", format_modifiers_code(active_mods));
                let mut lore = def.lore.clone();
                lore.push(format_preview_line(viewer_name, &preview_color));
                let mat = if !allowed {
                    if def.no_permission_lore.is_empty() {
                        lore.extend(gui_cfg.no_permission_item.lore.iter().cloned());
                    } else {
                        lore.extend(def.no_permission_lore.iter().cloned());
                    }
                    if gui_cfg.no_permission_item.material.eq_ignore_ascii_case("COPY") {
                        def.material.as_deref().unwrap_or("WHITE_CONCRETE")
                    } else {
                        &gui_cfg.no_permission_item.material
                    }
                } else {
                    lore.push(if selected {
                        gui_cfg.color.selected_text.clone()
                    } else {
                        gui_cfg.color.unselected_text.clone()
                    });
                    def.material.as_deref().unwrap_or("WHITE_CONCRETE")
                };
                let stack = make_item(mat, &name, &lore)?;
                return Some((stack, Some(SlotAction::Color(rgb.to_hex()))));
            }

            let code = parse_color_name_or_code(data)?;
            let allowed = has_color_perm(perms, code);
            let selected = parse_color_expression(current_color)
                .is_some_and(|(spec, _)| spec == crate::chatcolor::color::ColorSpec::Legacy(code));
            let name = def
                .name
                .clone()
                .unwrap_or_else(|| format!("&{code}{}", bundle.messages.color_name(code)));
            let preview_color = format!("&{code}{}", format_modifiers_code(active_mods));
            let mut lore = def.lore.clone();
            lore.push(format_preview_line(viewer_name, &preview_color));
            let mat = if !allowed {
                if def.no_permission_lore.is_empty() {
                    lore.extend(gui_cfg.no_permission_item.lore.iter().cloned());
                } else {
                    lore.extend(def.no_permission_lore.iter().cloned());
                }
                if gui_cfg.no_permission_item.material.eq_ignore_ascii_case("COPY") {
                    def.material.as_deref().unwrap_or("WHITE_CONCRETE")
                } else {
                    &gui_cfg.no_permission_item.material
                }
            } else {
                lore.push(if selected {
                    gui_cfg.color.selected_text.clone()
                } else {
                    gui_cfg.color.unselected_text.clone()
                });
                def.material.as_deref().unwrap_or("WHITE_CONCRETE")
            };
            let stack = make_item(mat, &name, &lore)?;
            Some((stack, Some(SlotAction::Color(code.to_string()))))
        }
        _ => None,
    }
}

fn make_item(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let key_str = normalize_material_key(material);
    let stack = ItemStack::of(&key_str, 1)
        .or_else(|_| ItemStack::of("minecraft:stone", 1))
        .ok()?;
    let mut meta = ItemMeta::new().name(to_text(name));
    if !lore.is_empty() {
        let lines: Vec<_> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }
    Some(stack)
}

fn normalize_material_key(material: &str) -> String {
    let trimmed = material.trim().to_ascii_lowercase();
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

fn play_sound(viewer: Uuid, sound_key: &str) {
    let trimmed = sound_key.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("NONE") {
        return;
    }
    let id = if trimmed.contains(':') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", trimmed.to_ascii_lowercase().replace('_', "."))
    };
    let p = Player::new(viewer);
    let pos = p
        .position()
        .map(|l| l.pos)
        .unwrap_or(soulshale_plugin::Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
    let _ = p.sound(&id, sound_source::UI, pos, 1.0, 1.0);
}

/// Handles an `InventoryClick` event if it belongs to an open ChatColor GUI.
/// Returns `true` when consumed.
pub fn handle_inventory_click(state: &Arc<RuntimeState>, e: &mut event::ClickEvent<'_>) -> bool {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return false;
    }
    let viewer = e.player();
    if !state.sessions.matches_menu_type(viewer, e.menu_type()) {
        return false;
    }
    let Some(session) = state.sessions.get_cloned(viewer) else {
        return false;
    };
    LockedSlots::top(session.data.menu_size).guard_click(e);
    if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
        return true;
    }
    let slot = e.slot() as u32;
    if let Some(action) = session.data.slot_actions.get(&slot).cloned() {
        handle_slot_click(state, viewer, &session.data, action);
    }
    true
}

/// Handles an `InventoryDrag` event if it belongs to an open ChatColor GUI.
/// Returns `true` when consumed.
pub fn handle_inventory_drag(state: &Arc<RuntimeState>, e: &mut event::DragEvent<'_>) -> bool {
    if e.flags() & menu_flag::PLUGIN == 0 {
        return false;
    }
    let viewer = e.player();
    if let Some(session) = state.sessions.get_cloned(viewer)
        && session.menu_type == e.menu_type()
    {
        LockedSlots::top(session.data.menu_size).guard_drag(e);
        return true;
    }
    false
}

/// Handles `InventoryClose` cleanup for ChatColor GUIs.
pub fn handle_inventory_close(state: &Arc<RuntimeState>, e: &event::MenuEvent<'_>) {
    let _ = state.sessions.close_if_container(e.player(), e.container());
}

/// Applies the player's effective ChatColor2 formatting to a filtered chat message.
pub fn apply_to_chat(state: &Arc<RuntimeState>, e: &mut event::PlayerTextEvent<'_>) {
    let msg = e.text();
    let bundle = state.bundle();
    if bundle.config.settings.ignore_symbol_prefixes
        && matches!(msg.chars().next(), Some('/' | '!' | '@' | '$' | '%'))
    {
        return;
    }
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
    if state.is_paused(std_uuid) {
        return;
    }
    let data = state.store.get(std_uuid);
    let perms = HostPermissionChecker::new(e.player());
    let effective = resolve_effective_color_raw(&bundle, &data, &perms);
    if effective.is_empty() {
        return;
    }
    let sanitized = if perms.has_permission("adminsuite.chatcolor.admin")
        || perms.has_permission("adminsuite.chatcolor.color.*")
    {
        msg.to_owned()
    } else {
        crate::chatcolor::color::strip_chat_color_codes(msg)
    };
    let formatted = format_chat_message(&sanitized, &effective, &bundle.config.placeholders);
    e.set_text(&to_text(&formatted));
}

/// Sends optional ChatColor2 join message.
pub fn on_player_join(state: &Arc<RuntimeState>, player: Uuid) {
    let bundle = state.bundle();
    if !bundle.config.settings.join_message {
        return;
    }
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(player));
    let data = state.store.get(std_uuid);
    let perms = HostPermissionChecker::new(player);
    let effective = resolve_effective_color_raw(&bundle, &data, &perms);
    let sample = apply_color_string(&effective, &effective);
    let prefix_color = apply_color_string("", &effective);
    let formatted = bundle
        .messages
        .current_color
        .replace("[color-name]", &sample)
        .replace("[color]", &prefix_color);
    let line = bundle.messages.with_prefix(&formatted);
    let _ = Player::new(player).send(to_text(&line));
}

/// Clears transient ChatColor2 session & pause state when a player disconnects.
pub fn on_player_leave(state: &Arc<RuntimeState>, player: Uuid) {
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(player));
    state.sessions.close(player);
    state.paused.write().remove(&std_uuid);
}

/// Finds the next MiniMessage-like tag span (`<tag>`, `<click:...>`, `</click>`, `<#ff5500>`)
/// while ignoring ordinary math comparisons such as `1 < 2 and 3 > 1`.
fn find_next_minimessage_tag(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        if j >= bytes.len() {
            return None;
        }
        let is_closing = bytes[j] == b'/';
        if is_closing {
            j += 1;
        }
        if j >= bytes.len() {
            i += 1;
            continue;
        }
        let first = bytes[j];
        let valid_head = first.is_ascii_alphabetic() || (!is_closing && first == b'#');
        if !valid_head {
            i += 1;
            continue;
        }
        j += 1;
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'-')
        {
            j += 1;
        }
        if j >= bytes.len() {
            i += 1;
            continue;
        }
        if bytes[j] == b'>' {
            return Some((i, j + 1));
        }
        if is_closing || bytes[j] != b':' {
            i += 1;
            continue;
        }
        // Scan tag arguments until closing '>' (respecting single/double quotes).
        j += 1;
        let mut quote: Option<u8> = None;
        let mut found_end = None;
        while j < bytes.len() {
            let b = bytes[j];
            if b == b'\n' || b == b'\r' {
                break;
            }
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'\'' || b == b'"' {
                quote = Some(b);
            } else if b == b'>' {
                found_end = Some(j + 1);
                break;
            }
            j += 1;
        }
        if let Some(end) = found_end {
            return Some((i, end));
        }
        i += 1;
    }
    None
}

/// Applies `effective_color` to a chat message while preserving configured literal
/// placeholders (e.g. `[item]`, `[inv]`, `[ender]`, `[pos]`) and MiniMessage tag spans
/// (e.g. `<click:...>`, `<hover:...>`, `</click>`).
#[must_use]
pub fn format_chat_message(message: &str, effective_color: &str, skip_tokens: &[String]) -> String {
    let mut out = String::with_capacity(message.len() * 2);
    let mut rest = message;
    while !rest.is_empty() {
        let mut earliest_lit: Option<(usize, &str)> = None;
        for tok in skip_tokens {
            if tok.is_empty() {
                continue;
            }
            if let Some(pos) = rest.find(tok.as_str()) {
                match earliest_lit {
                    None => earliest_lit = Some((pos, tok.as_str())),
                    Some((prev_pos, _)) if pos < prev_pos => {
                        earliest_lit = Some((pos, tok.as_str()));
                    }
                    _ => {}
                }
            }
        }
        let earliest_tag = find_next_minimessage_tag(rest);

        enum NextSpan<'a> {
            Literal(usize, &'a str),
            Tag(usize, usize),
        }

        let next = match (earliest_lit, earliest_tag) {
            (None, None) => None,
            (Some((p, t)), None) => Some(NextSpan::Literal(p, t)),
            (None, Some((s, e))) => Some(NextSpan::Tag(s, e)),
            (Some((lp, lt)), Some((ts, te))) => {
                if lp <= ts {
                    Some(NextSpan::Literal(lp, lt))
                } else {
                    Some(NextSpan::Tag(ts, te))
                }
            }
        };

        let Some(span) = next else {
            out.push_str(&apply_color_string(rest, effective_color));
            break;
        };

        match span {
            NextSpan::Literal(pos, tok) => {
                if pos > 0 {
                    out.push_str(&apply_color_string(&rest[..pos], effective_color));
                }
                out.push_str("&r");
                out.push_str(tok);
                rest = &rest[pos + tok.len()..];
            }
            NextSpan::Tag(start, end) => {
                if start > 0 {
                    out.push_str(&apply_color_string(&rest[..start], effective_color));
                }
                out.push_str(&rest[start..end]);
                rest = &rest[end..];
            }
        }
    }
    out
}

fn handle_slot_click(
    state: &Arc<RuntimeState>,
    viewer: Uuid,
    session: &ChatColorMenuSession,
    action: SlotAction,
) {
    let bundle = state.bundle();
    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
    let perms = HostPermissionChecker::new(viewer);

    match action {
        SlotAction::TogglePause => {
            let now_paused = state.toggle_pause(std_uuid);
            play_sound(viewer, &bundle.gui.config.select_sound);
            let status_msg = if now_paused {
                bundle.messages.with_prefix("&eĐã tạm dừng màu chat cá nhân.")
            } else {
                bundle.messages.with_prefix("&aĐã bật lại màu chat cá nhân.")
            };
            let _ = Player::new(viewer).send(to_text(&status_msg));
            let st = Arc::clone(state);
            let inv_name = session.inventory_name.clone();
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_gui(&st, pctx, viewer, &inv_name);
                Ok(())
            });
        }
        SlotAction::OpenInventory(target_inv) => {
            play_sound(viewer, &bundle.gui.config.select_sound);
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_gui(&st, pctx, viewer, &target_inv);
                Ok(())
            });
        }
        SlotAction::Color(target) => {
            if target.eq_ignore_ascii_case("default") {
                let def = bundle.config.settings.default_color.clone();
                let _ = state.store.set_color(std_uuid, &def);
                play_sound(viewer, &bundle.gui.config.select_sound);
                let msg = bundle.messages.with_prefix(
                    &bundle
                        .messages
                        .set_own_color
                        .replace("[color-name]", &bundle.messages.default),
                );
                let _ = Player::new(viewer).send(to_text(&msg));
                let st = Arc::clone(state);
                let inv_name = session.inventory_name.clone();
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_gui(&st, pctx, viewer, &inv_name);
                    Ok(())
                });
                return;
            }
            if let Some(custom_name) = target.strip_prefix('%') {
                if !has_custom_color_perm(&perms, custom_name) {
                    play_sound(viewer, &bundle.gui.config.error_sound);
                    let msg = bundle
                        .messages
                        .with_prefix(&bundle.messages.no_custom_color_permissions);
                    let _ = Player::new(viewer).send(to_text(&msg));
                    return;
                }
                let raw_val = bundle
                    .get_custom_color(custom_name)
                    .map(|(_, v)| v.to_owned())
                    .unwrap_or_else(|| bundle.config.settings.default_color.clone());
                let _ = state.store.set_color(std_uuid, format!("%{custom_name}"));
                play_sound(viewer, &bundle.gui.config.select_sound);
                let preview = apply_color_string(custom_name, &raw_val);
                let msg = bundle.messages.with_prefix(
                    &bundle
                        .messages
                        .set_own_color
                        .replace("[color-name]", &preview),
                );
                let _ = Player::new(viewer).send(to_text(&msg));
                let st = Arc::clone(state);
                let inv_name = session.inventory_name.clone();
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_gui(&st, pctx, viewer, &inv_name);
                    Ok(())
                });
                return;
            }
            if let Some(rgb) = parse_gui_hex_color(&target) {
                if !has_hex_perm(&perms) {
                    play_sound(viewer, &bundle.gui.config.error_sound);
                    let msg = bundle
                        .messages
                        .with_prefix(&bundle.messages.no_hex_permissions);
                    let _ = Player::new(viewer).send(to_text(&msg));
                    return;
                }
                let current = state.store.get(std_uuid);
                let mods = if current.is_custom() {
                    Vec::new()
                } else {
                    extract_modifiers(&current.color)
                };
                let hex_prefix = rgb.to_legacy_hex();
                let new_color = format!("{hex_prefix}{}", format_modifiers_code(&mods));
                let _ = state.store.set_color(std_uuid, &new_color);
                play_sound(viewer, &bundle.gui.config.select_sound);
                let preview = format!("{hex_prefix}{}", rgb.to_hex().to_ascii_uppercase());
                let msg = bundle.messages.with_prefix(
                    &bundle
                        .messages
                        .set_own_color
                        .replace("[color-name]", &preview),
                );
                let _ = Player::new(viewer).send(to_text(&msg));
                let st = Arc::clone(state);
                let inv_name = session.inventory_name.clone();
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let _ = open_gui(&st, pctx, viewer, &inv_name);
                    Ok(())
                });
                return;
            }
            let Some(code) = parse_color_name_or_code(&target) else {
                play_sound(viewer, &bundle.gui.config.error_sound);
                return;
            };
            if !has_color_perm(&perms, code) {
                play_sound(viewer, &bundle.gui.config.error_sound);
                let msg = bundle.messages.with_prefix(
                    &bundle
                        .messages
                        .no_color_perms
                        .replace("[color]", bundle.messages.color_name(code)),
                );
                let _ = Player::new(viewer).send(to_text(&msg));
                return;
            }
            let current = state.store.get(std_uuid);
            let mods = if current.is_custom() {
                Vec::new()
            } else {
                extract_modifiers(&current.color)
            };
            let new_color = format!("&{code}{}", format_modifiers_code(&mods));
            let _ = state.store.set_color(std_uuid, &new_color);
            play_sound(viewer, &bundle.gui.config.select_sound);
            let preview = format!("&{code}{}", bundle.messages.color_name(code));
            let msg = bundle.messages.with_prefix(
                &bundle
                    .messages
                    .set_own_color
                    .replace("[color-name]", &preview),
            );
            let _ = Player::new(viewer).send(to_text(&msg));
            let st = Arc::clone(state);
            let inv_name = session.inventory_name.clone();
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_gui(&st, pctx, viewer, &inv_name);
                Ok(())
            });
        }
        SlotAction::Modifier(mod_ch) => {
            if !has_modifier_perm(&perms, mod_ch) {
                play_sound(viewer, &bundle.gui.config.error_sound);
                let msg = bundle.messages.with_prefix(
                    &bundle
                        .messages
                        .no_mod_perms
                        .replace("[modifier]", bundle.messages.modifier_name(mod_ch)),
                );
                let _ = Player::new(viewer).send(to_text(&msg));
                return;
            }
            let current = state.store.get(std_uuid);
            if current.is_custom() {
                play_sound(viewer, &bundle.gui.config.error_sound);
                let msg = bundle
                    .messages
                    .with_prefix(&bundle.messages.cannot_modify_custom_color);
                let _ = Player::new(viewer).send(to_text(&msg));
                return;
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
            play_sound(viewer, &bundle.gui.config.select_sound);
            let preview = apply_color_string(&new_color, &new_color);
            let msg = bundle.messages.with_prefix(
                &bundle
                    .messages
                    .set_own_color
                    .replace("[color-name]", &preview),
            );
            let _ = Player::new(viewer).send(to_text(&msg));
            let st = Arc::clone(state);
            let inv_name = session.inventory_name.clone();
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_gui(&st, pctx, viewer, &inv_name);
                Ok(())
            });
        }
    }
}
