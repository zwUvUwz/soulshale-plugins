//! Interactive Chest GUIs powered by `abi_support::menu::OpenMenuTracker` (ZERO NBTAPI).
//!
//! Provides:
//! - Paginated **Tags Selector GUI** with All / Unlocked / Locked filtering, sorting
//!   (Config Order / Name A-Z / Price Low-High), search filtering, custom heads & banner patterns,
//!   right-click tag preview, click-to-equip, click-to-purchase (Vault / PlayerPoints / Level /
//!   Material / Placeholder), and click-to-clear player head.
//! - **Tag Colors GUI** loaded from `colors.yml` with per-color permission icons, preview, and
//!   one-click dyeing for dyeable tags.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, LockedSlots, Menu, Player, Uuid, World, event, services};
use uuid::Uuid as StdUuid;

use crate::config::{LoadedBundle, TagDef};
use crate::economy::{self, PurchaseOutcome};
use crate::items::{GuiIconRequest, build_filler_item, build_gui_item, build_spec_item};
use crate::placeholders::{
    HostPermissionChecker, PermissionChecker, PlaceholderState, player_has_color, player_has_tag,
    render_active_tag,
};
use crate::service;
use crate::storage::{PlayerTagData, TagStorage};
use crate::text::{apply_tag_color, format_price, parse_sound_spec, strip_color_codes, to_text};

/// Slot index for the Sort toggle button in the bottom bar (when unobstructed).
pub const SORT_BUTTON_SLOT: u32 = 51;

/// Slot index for the Colors shortcut button in the bottom bar (when unobstructed).
pub const COLORS_SHORTCUT_SLOT: u32 = 47;

/// Tag visibility filter in the Tags Selector GUI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagFilter {
    /// Display all tags.
    #[default]
    All,
    /// Display only tags the player has unlocked.
    Unlocked,
    /// Display only tags the player has NOT yet unlocked.
    Locked,
}

impl TagFilter {
    /// Maps DB `selected_filter` integer into [`TagFilter`].
    #[must_use]
    pub const fn from_db(v: i32) -> Self {
        match v {
            1 => Self::Unlocked,
            2 => Self::Locked,
            _ => Self::All,
        }
    }

    /// Maps [`TagFilter`] into DB `selected_filter` integer.
    #[must_use]
    pub const fn to_db(self) -> i32 {
        match self {
            Self::All => 0,
            Self::Unlocked => 1,
            Self::Locked => 2,
        }
    }

    /// Advances to the next filter state.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Unlocked,
            Self::Unlocked => Self::Locked,
            Self::Locked => Self::All,
        }
    }

    /// Human-readable label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All Tags",
            Self::Unlocked => "Unlocked Only",
            Self::Locked => "Locked Only",
        }
    }
}

/// Tag ordering mode in the Tags Selector GUI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagSort {
    /// Original YAML declaration order from `tags.yml`.
    #[default]
    ConfigOrder,
    /// Alphabetical ascending by stripped display name / ID.
    NameAsc,
    /// Price ascending (free tags first, then cheapest to most expensive).
    PriceAsc,
}

impl TagSort {
    /// Cycles to the next sort mode.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::ConfigOrder => Self::NameAsc,
            Self::NameAsc => Self::PriceAsc,
            Self::PriceAsc => Self::ConfigOrder,
        }
    }

    /// Human-readable label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConfigOrder => "Default Order",
            Self::NameAsc => "Name (A-Z)",
            Self::PriceAsc => "Price (Low-High)",
        }
    }
}

/// Which GUI view is currently open for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// Paginated Tags Selector GUI.
    TagsSelector,
    /// Tag Colors Selector GUI.
    ColorsSelector,
}

/// Action bound to a specific clicked slot in an active GUI session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlotAction {
    /// Click a tag icon (`tag_id`).
    Tag(String),
    /// Click a dye color icon (`color_id`).
    Color(String),
    /// Move to previous page.
    PrevPage,
    /// Move to next page.
    NextPage,
    /// Clear active tag (player head button).
    ClearTag,
    /// Cycle tag filter (`All` -> `Unlocked` -> `Locked`).
    CycleFilter,
    /// Cycle sort order (`ConfigOrder` -> `NameAsc` -> `PriceAsc`).
    CycleSort,
    /// Open the Tag Colors GUI.
    OpenColors,
    /// Return from Colors GUI to Tags GUI.
    BackToTags,
    /// Close the GUI (with optional configured command).
    Close(String),
}

/// Per-player open GUI session state tracked inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct TagMenuSession {
    /// Active menu view type.
    pub kind: MenuKind,
    /// Inventory size (rows * 9).
    pub menu_size: u32,
    /// Current 0-based page index (for Tags GUI).
    pub page: usize,
    /// Current filter mode.
    pub filter: TagFilter,
    /// Current sort order.
    pub sort: TagSort,
    /// Optional case-insensitive search substring.
    pub search: Option<String>,
    /// Target player UUID being edited (usually same as viewer).
    pub target_player: Uuid,
    /// Tag ID waiting to be equipped upon picking a color in Colors GUI.
    pub pending_tag_for_color: Option<String>,
    /// Slot -> bound action mapping.
    pub slot_actions: HashMap<u32, SlotAction>,
}

/// Shared concurrent runtime state owned by [`crate::ChatTags`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory.
    pub data_dir: PathBuf,
    /// Hot-reloadable configuration/tags/colors bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Multi-language catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Persistent SQLite WAL storage + cache.
    pub storage: Arc<TagStorage>,
    /// Tracked open GUI sessions.
    pub sessions: OpenMenuTracker<TagMenuSession>,
    /// Shared placeholder resolver state.
    pub placeholder_state: Arc<PlaceholderState>,
}

impl RuntimeState {
    /// Returns a cheap snapshot of the currently active [`LoadedBundle`].
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml`, `tags.yml`, `new_tags.yml`, `colors.yml`, and books from disk.
    pub fn reload(&self) -> crate::error::ChatTagsResult<Arc<LoadedBundle>> {
        let dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&dir)?);
        *self.bundle.write() = Arc::clone(&fresh);
        *self.placeholder_state.bundle.write() = Arc::clone(&fresh);
        service::update_global_bundle(Arc::clone(&fresh));
        self.i18n.reload();
        Ok(fresh)
    }
}

/// Pure function: filters (`filter`, `search`) and sorts (`sort`) indices into `tags`.
#[must_use]
pub fn filter_and_sort_tags(
    tags: &[TagDef],
    data: &PlayerTagData,
    perms: &dyn PermissionChecker,
    filter: TagFilter,
    sort: TagSort,
    search: Option<&str>,
) -> Vec<usize> {
    let query = search.map(|q| q.trim().to_ascii_lowercase()).filter(|q| !q.is_empty());

    let mut indices: Vec<usize> = tags
        .iter()
        .enumerate()
        .filter(|(_, tag)| {
            let unlocked = player_has_tag(tag, data, perms);
            let passes_filter = match filter {
                TagFilter::All => true,
                TagFilter::Unlocked => unlocked,
                TagFilter::Locked => !unlocked,
            };
            if !passes_filter {
                return false;
            }
            if let Some(ref q) = query {
                let id_match = tag.id.to_ascii_lowercase().contains(q);
                let name_match = strip_color_codes(&tag.displayname)
                    .to_ascii_lowercase()
                    .contains(q);
                let raw_tag_match = strip_color_codes(&tag.tag)
                    .to_ascii_lowercase()
                    .contains(q);
                id_match || name_match || raw_tag_match
            } else {
                true
            }
        })
        .map(|(i, _)| i)
        .collect();

    match sort {
        TagSort::ConfigOrder => {}
        TagSort::NameAsc => {
            indices.sort_by(|&a, &b| {
                let na = strip_color_codes(&tags[a].displayname).to_ascii_lowercase();
                let nb = strip_color_codes(&tags[b].displayname).to_ascii_lowercase();
                na.cmp(&nb).then_with(|| tags[a].id.cmp(&tags[b].id))
            });
        }
        TagSort::PriceAsc => {
            indices.sort_by(|&a, &b| {
                tags[a]
                    .price
                    .total_cmp(&tags[b].price)
                    .then_with(|| a.cmp(&b))
            });
        }
    }
    indices
}

/// Pure pagination helper returning `(clamped_page, total_pages, page_slice)`.
#[must_use]
pub fn paginate_indices(items: &[usize], page: usize, per_page: usize) -> (usize, usize, &[usize]) {
    let per = per_page.max(1);
    let total_pages = items.len().div_ceil(per).max(1);
    let clamped = page.min(total_pages - 1);
    let start = clamped * per;
    let end = (start + per).min(items.len());
    (clamped, total_pages, &items[start..end])
}

/// Opens the paginated Tags Selector GUI for `viewer` targeting `target_player`.
#[allow(clippy::too_many_arguments)]
pub fn open_tags_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target_player: Uuid,
    page: usize,
    filter: Option<TagFilter>,
    sort: TagSort,
    search: Option<String>,
) -> Result<()> {
    let bundle = state.bundle();
    let cfg = &bundle.config;
    let target_std = StdUuid::from_bytes(uuid_to_bytes(target_player));
    let data = state.storage.get_cached(target_std);
    let perms = HostPermissionChecker::new(target_player);

    // Apply forced filter mode unless player holds bypass permission.
    let effective_filter = if cfg.force_filter_enabled
        && !perms.has_permission(&cfg.permissions.forced_filter_bypass)
        && !perms.has_permission(&cfg.permissions.admin)
    {
        if cfg.force_filter_mode.eq_ignore_ascii_case("UNLOCKED") {
            TagFilter::Unlocked
        } else {
            TagFilter::All
        }
    } else {
        filter.unwrap_or_else(|| TagFilter::from_db(data.selected_filter))
    };

    let rows = cfg.tags_rows.clamp(1, 6);
    let menu_size = rows * 9;
    let content_slots: Vec<u32> = cfg
        .tags_slots
        .iter()
        .copied()
        .filter(|&s| s < menu_size)
        .collect();
    let per_page = content_slots.len().max(1);

    let filtered = filter_and_sort_tags(
        &bundle.tags,
        &data,
        &perms,
        effective_filter,
        sort,
        search.as_deref(),
    );
    let (clamped_page, total_pages, page_slice) = paginate_indices(&filtered, page, per_page);

    let title_raw = cfg
        .messages
        .tags_title
        .replace("{PAGE}", &(clamped_page + 1).to_string())
        .replace("{MAX}", &total_pages.to_string());
    let title = if let Some(ref q) = search {
        format!("{title_raw} &7[{q}]")
    } else {
        title_raw
    };

    let mut menu = Menu::chest(rows, to_text(&title));
    let mut slot_actions: HashMap<u32, SlotAction> = HashMap::new();

    // 1. Border / filler stained glass panes
    if cfg.fill_tags.enabled
        && let Some(filler_proto) = build_filler_item(&cfg.fill_tags)
    {
        let fill_targets: Vec<u32> = if cfg.fill_tags.slots.is_empty() {
            (0..menu_size)
                .filter(|s| !content_slots.contains(s))
                .collect()
        } else {
            cfg.fill_tags
                .slots
                .iter()
                .copied()
                .filter(|&s| s < menu_size)
                .collect()
        };
        for slot in fill_targets {
            if let Ok(copy) = filler_proto.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }

    // 2. Tag icons for current page
    let target_name = Player::new(target_player)
        .name()
        .unwrap_or_else(|_| data.playername.clone());
    for (&slot, &tag_idx) in content_slots.iter().zip(page_slice.iter()) {
        let Some(tag) = bundle.tags.get(tag_idx) else {
            continue;
        };
        if let Some(stack) = build_tag_icon(&bundle, tag, &data, &perms, &target_name) {
            menu = menu.set(slot, stack);
            slot_actions.insert(slot, SlotAction::Tag(tag.id.clone()));
        }
    }

    // 3. Player head (active tag summary & click-to-clear)
    let active_rendered = render_active_tag(&bundle, &data);
    if cfg.items.player_slot >= 0 && (cfg.items.player_slot as u32) < menu_size {
        let p_slot = cfg.items.player_slot as u32;
        let spec = if active_rendered.is_some() {
            &cfg.items.player_active
        } else {
            &cfg.items.player_inactive
        };
        let active_str = active_rendered
            .as_deref()
            .unwrap_or(&cfg.messages.placeholders.tag.none);
        if let Some(stack) = build_spec_item(spec, &target_name, &|s| {
            s.replace("{PLAYER}", &target_name)
                .replace("{TAG}", active_str)
        }) {
            menu = menu.set(p_slot, stack);
            slot_actions.insert(p_slot, SlotAction::ClearTag);
        }
    }

    // 4. Pagination arrows
    if clamped_page > 0
        && cfg.items.prev_page_slot >= 0
        && (cfg.items.prev_page_slot as u32) < menu_size
        && let Some(stack) = build_spec_item(&cfg.items.prev_page, &target_name, &|s| s.to_owned())
    {
        let s = cfg.items.prev_page_slot as u32;
        menu = menu.set(s, stack);
        slot_actions.insert(s, SlotAction::PrevPage);
    }
    if clamped_page + 1 < total_pages
        && cfg.items.next_page_slot >= 0
        && (cfg.items.next_page_slot as u32) < menu_size
        && let Some(stack) = build_spec_item(&cfg.items.next_page, &target_name, &|s| s.to_owned())
    {
        let s = cfg.items.next_page_slot as u32;
        menu = menu.set(s, stack);
        slot_actions.insert(s, SlotAction::NextPage);
    }

    // 5. Close button
    if cfg.show_close_item
        && cfg.items.close_slot >= 0
        && (cfg.items.close_slot as u32) < menu_size
        && let Some(stack) = build_spec_item(&cfg.items.close, &target_name, &|s| s.to_owned())
    {
        let s = cfg.items.close_slot as u32;
        menu = menu.set(s, stack);
        slot_actions.insert(s, SlotAction::Close(cfg.items.close.command.clone()));
    }

    // 6. Filter toggle button
    if cfg.items.filter_slot >= 0 && (cfg.items.filter_slot as u32) < menu_size {
        let s = cfg.items.filter_slot as u32;
        let base_spec = match effective_filter {
            TagFilter::All => &cfg.items.filter_all,
            TagFilter::Unlocked | TagFilter::Locked => &cfg.items.filter_unlocked,
        };
        let extra_lore = vec![
            format!("&7Mode: &f{}", effective_filter.label()),
            format!("&7Showing: &e{} &7tags", filtered.len()),
            "&eClick to cycle filter (All / Unlocked / Locked).".to_owned(),
        ];
        let mut lore = base_spec.lore.clone();
        if lore.is_empty() {
            lore = extra_lore;
        } else {
            lore.push(format!("&7Current: &f{}", effective_filter.label()));
        }
        if let Some(stack) = build_gui_item(&GuiIconRequest {
            material: &base_spec.material,
            texture: &base_spec.texture,
            player_name: &target_name,
            banner_pattern: "",
            custom_model_data: base_spec.custom_model_data,
            hide_flags: base_spec.hide_flags,
            unbreakable: base_spec.unbreakable,
            glow: effective_filter != TagFilter::All,
            displayname: &format!("&bFilter: &f{}", effective_filter.label()),
            lore: &lore,
        }) {
            menu = menu.set(s, stack);
            slot_actions.insert(s, SlotAction::CycleFilter);
        }
    }

    // 7. Sort button (slot 51 if free in bottom bar)
    if SORT_BUTTON_SLOT < menu_size
        && !slot_actions.contains_key(&SORT_BUTTON_SLOT)
        && !content_slots.contains(&SORT_BUTTON_SLOT)
    {
        let sort_lore = vec![
            format!("&7Current: &e{}", sort.label()),
            "&7Click to cycle sort order.".to_owned(),
        ];
        if let Some(stack) = build_gui_item(&GuiIconRequest {
            material: "COMPARATOR",
            texture: "",
            player_name: &target_name,
            banner_pattern: "",
            custom_model_data: 0,
            hide_flags: true,
            unbreakable: false,
            glow: sort != TagSort::ConfigOrder,
            displayname: "&6Sort Tags",
            lore: &sort_lore,
        }) {
            menu = menu.set(SORT_BUTTON_SLOT, stack);
            slot_actions.insert(SORT_BUTTON_SLOT, SlotAction::CycleSort);
        }
    }

    // 8. Colors shortcut button (slot 47 if free in bottom bar)
    if COLORS_SHORTCUT_SLOT < menu_size
        && !slot_actions.contains_key(&COLORS_SHORTCUT_SLOT)
        && !content_slots.contains(&COLORS_SHORTCUT_SLOT)
        && !bundle.colors.is_empty()
    {
        let color_lore = vec![
            format!("&7Current color: &f{}", data.selected_color),
            "&eClick to customize your tag color.".to_owned(),
        ];
        if let Some(stack) = build_gui_item(&GuiIconRequest {
            material: "MAGENTA_DYE",
            texture: "",
            player_name: &target_name,
            banner_pattern: "",
            custom_model_data: 0,
            hide_flags: true,
            unbreakable: false,
            glow: false,
            displayname: "&dTag Colors",
            lore: &color_lore,
        }) {
            menu = menu.set(COLORS_SHORTCUT_SLOT, stack);
            slot_actions.insert(COLORS_SHORTCUT_SLOT, SlotAction::OpenColors);
        }
    }

    let menu_type = format!("minecraft:generic_9x{rows}");
    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "chattags_tags",
        menu_type,
        TagMenuSession {
            kind: MenuKind::TagsSelector,
            menu_size,
            page: clamped_page,
            filter: effective_filter,
            sort,
            search,
            target_player,
            pending_tag_for_color: None,
            slot_actions,
        },
    );
    Ok(())
}

/// Opens the Tag Colors Selector GUI (`colors.yml`) for `viewer`.
pub fn open_colors_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    target_player: Uuid,
    pending_tag_for_color: Option<String>,
) -> Result<()> {
    let bundle = state.bundle();
    let cfg = &bundle.config;
    let rows = cfg.colors_rows.clamp(1, 6);
    let menu_size = rows * 9;
    let target_std = StdUuid::from_bytes(uuid_to_bytes(target_player));
    let data = state.storage.get_cached(target_std);
    let perms = HostPermissionChecker::new(target_player);
    let target_name = Player::new(target_player)
        .name()
        .unwrap_or_else(|_| data.playername.clone());

    let mut menu = Menu::chest(rows, to_text(&cfg.messages.colors_title));
    let mut slot_actions: HashMap<u32, SlotAction> = HashMap::new();

    if cfg.fill_colors.enabled
        && let Some(filler_proto) = build_filler_item(&cfg.fill_colors)
    {
        for slot in 0..menu_size {
            if let Ok(copy) = filler_proto.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }

    let preview_msg = if cfg.preview.enabled {
        cfg.messages.right_click_to_preview.as_str()
    } else {
        ""
    };

    for color in &bundle.colors {
        if !color.enabled || color.slot >= menu_size {
            continue;
        }
        let unlocked = player_has_color(color, &perms);
        let spec = if unlocked {
            &color.unlocked_item
        } else {
            &color.locked_item
        };
        let is_active = data.selected_color.eq_ignore_ascii_case(&color.id);
        let mut lore: Vec<String> = spec
            .lore
            .iter()
            .filter_map(|line| {
                let replaced = line.replace("{RIGHT-CLICK-TO-PREVIEW-MESSAGE}", preview_msg);
                if line.contains("{RIGHT-CLICK-TO-PREVIEW-MESSAGE}") && preview_msg.is_empty() {
                    None
                } else {
                    Some(replaced)
                }
            })
            .collect();
        if is_active {
            lore.push("&a✓ Currently active color".to_owned());
        }
        if let Some(stack) = build_gui_item(&GuiIconRequest {
            material: &spec.material,
            texture: &spec.texture,
            player_name: &target_name,
            banner_pattern: "",
            custom_model_data: spec.custom_model_data,
            hide_flags: spec.hide_flags,
            unbreakable: spec.unbreakable,
            glow: spec.glow || is_active,
            displayname: &spec.displayname,
            lore: &lore,
        }) {
            menu = menu.set(color.slot, stack);
            slot_actions.insert(color.slot, SlotAction::Color(color.id.clone()));
        }
    }

    if cfg.items.back_to_tags_slot >= 0
        && (cfg.items.back_to_tags_slot as u32) < menu_size
        && let Some(stack) =
            build_spec_item(&cfg.items.back_to_tags, &target_name, &|s| s.to_owned())
    {
        let s = cfg.items.back_to_tags_slot as u32;
        menu = menu.set(s, stack);
        slot_actions.insert(s, SlotAction::BackToTags);
    }

    if cfg.items.close_colors_slot >= 0
        && (cfg.items.close_colors_slot as u32) < menu_size
        && let Some(stack) =
            build_spec_item(&cfg.items.close_colors, &target_name, &|s| s.to_owned())
    {
        let s = cfg.items.close_colors_slot as u32;
        menu = menu.set(s, stack);
        slot_actions.insert(
            s,
            SlotAction::Close(cfg.items.close_colors.command.clone()),
        );
    }

    let menu_type = format!("minecraft:generic_9x{rows}");
    let container_id = ctx.player(viewer).open(&menu)?;
    state.sessions.open(
        viewer,
        container_id,
        "chattags_colors",
        menu_type,
        TagMenuSession {
            kind: MenuKind::ColorsSelector,
            menu_size,
            page: 0,
            filter: TagFilter::from_db(data.selected_filter),
            sort: TagSort::ConfigOrder,
            search: None,
            target_player,
            pending_tag_for_color,
            slot_actions,
        },
    );
    Ok(())
}

fn build_tag_icon(
    bundle: &LoadedBundle,
    tag: &TagDef,
    data: &PlayerTagData,
    perms: &dyn PermissionChecker,
    player_name: &str,
) -> Option<soulshale_plugin::ItemStack> {
    let cfg = &bundle.config;
    let unlocked = player_has_tag(tag, data, perms);
    let selected = data.selected_tag.eq_ignore_ascii_case(&tag.id);
    let effective_color = bundle.resolve_color_code(tag, &data.selected_color);
    let rendered_tag = apply_tag_color(&tag.tag, &effective_color);
    let rendered_rec = apply_tag_color(&tag.recognition_title, &effective_color);

    let locked_cfg = &cfg.items.locked_tag_icon;
    let use_locked_override = !unlocked && locked_cfg.enabled;

    let displayname = if !unlocked && locked_cfg.enabled && locked_cfg.obfuscate_enabled {
        apply_tag_color(&tag.displayname, &locked_cfg.obfuscate_displayname)
    } else if !unlocked {
        apply_tag_color(&tag.displayname, "&c")
    } else {
        apply_tag_color(&tag.displayname, &effective_color)
    };

    let tag_preview_for_lore = if !unlocked && locked_cfg.enabled && locked_cfg.obfuscate_enabled {
        format!(
            "{}{}",
            locked_cfg.obfuscate_tag_lore,
            strip_color_codes(&rendered_tag)
        )
    } else {
        rendered_tag.clone()
    };

    let dyeable_line = if tag.dyeable {
        cfg.messages.dyeable.as_str()
    } else {
        ""
    };
    let preview_line = if cfg.preview.enabled {
        cfg.messages.right_click_to_preview.as_str()
    } else {
        ""
    };
    let price_str = format_price(tag.price);

    let template_lore = if selected {
        &tag.lore.selected
    } else if unlocked {
        &tag.lore.unlocked
    } else {
        &tag.lore.locked
    };

    let lore: Vec<String> = template_lore
        .iter()
        .filter_map(|line| {
            if line.trim() == "{DYEABLE}" && dyeable_line.is_empty() {
                return None;
            }
            if line.trim() == "{RIGHT-CLICK-TO-PREVIEW-MESSAGE}" && preview_line.is_empty() {
                return None;
            }
            let formatted = line
                .replace("{TAG}", &tag_preview_for_lore)
                .replace("{RECOGNITION-TITLE}", &rendered_rec)
                .replace("{DYEABLE}", dyeable_line)
                .replace("{RIGHT-CLICK-TO-PREVIEW-MESSAGE}", preview_line)
                .replace("{PRICE}", &price_str)
                .replace("{PLAYER}", player_name);
            Some(formatted)
        })
        .collect();

    let (material, texture, cmd, pattern) = if use_locked_override {
        (
            locked_cfg.material.as_str(),
            locked_cfg.texture.as_str(),
            locked_cfg.custom_model_data,
            "",
        )
    } else {
        (
            tag.resolved_material.as_str(),
            tag.texture.as_str(),
            tag.custom_model_data,
            tag.pattern.as_str(),
        )
    };

    build_gui_item(&GuiIconRequest {
        material,
        texture,
        player_name,
        banner_pattern: pattern,
        custom_model_data: cmd,
        hide_flags: tag.hide_flags,
        unbreakable: tag.unbreakable,
        glow: selected,
        displayname: &displayname,
        lore: &lore,
    })
}

/// Subscribes to inventory click, drag, close, player join, and player leave events.
pub fn register_events(load: &mut Load<crate::ChatTags, Concurrent>) -> Result<()> {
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
        let is_right_click = e.button() == 1;
        let is_shift_click = e.click() == click::QUICK_MOVE;

        handle_slot_click(
            &plugin.state,
            ctx,
            viewer,
            &session.data,
            action,
            is_right_click,
            is_shift_click,
        );
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if let Some(session) = plugin.state.sessions.get_cloned(player)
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
        let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
        let _ = plugin.state.storage.ensure_player_join(std_uuid, e.name());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.sessions.close(e.player());
        Ok(())
    })?;

    Ok(())
}

fn handle_slot_click(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    session: &TagMenuSession,
    action: SlotAction,
    is_right_click: bool,
    is_shift_click: bool,
) {
    let bundle = state.bundle();
    let cfg = &bundle.config;
    let target = session.target_player;
    let target_std = StdUuid::from_bytes(uuid_to_bytes(target));
    let target_name = Player::new(target).name().unwrap_or_default();
    let perms = HostPermissionChecker::new(target);

    match action {
        SlotAction::PrevPage => {
            play_tags_sound(&bundle, viewer, "previous-page");
            let _ = open_tags_gui(
                state,
                ctx,
                viewer,
                target,
                session.page.saturating_sub(1),
                Some(session.filter),
                session.sort,
                session.search.clone(),
            );
        }
        SlotAction::NextPage => {
            play_tags_sound(&bundle, viewer, "next-page");
            let _ = open_tags_gui(
                state,
                ctx,
                viewer,
                target,
                session.page + 1,
                Some(session.filter),
                session.sort,
                session.search.clone(),
            );
        }
        SlotAction::CycleFilter => {
            if !cfg.permissions.filter.eq_ignore_ascii_case("none")
                && !perms.has_permission(&cfg.permissions.filter)
                && !perms.has_permission(&cfg.permissions.admin)
            {
                let _ = Player::new(viewer).send(to_text(&cfg.messages.filter_no_permission));
                play_tags_sound(&bundle, viewer, "unlocked-tags-no-permission");
                return;
            }
            let next_filter = session.filter.next();
            let _ = state.storage.set_selected_filter(
                target_std,
                Some(&target_name),
                next_filter.to_db(),
            );
            let sound_key = if next_filter == TagFilter::All {
                "unlocked-tags-mode-off"
            } else {
                "unlocked-tags-mode-on"
            };
            play_tags_sound(&bundle, viewer, sound_key);
            let _ = open_tags_gui(
                state,
                ctx,
                viewer,
                target,
                0,
                Some(next_filter),
                session.sort,
                session.search.clone(),
            );
        }
        SlotAction::CycleSort => {
            play_tags_sound(&bundle, viewer, "previous-page");
            let _ = open_tags_gui(
                state,
                ctx,
                viewer,
                target,
                0,
                Some(session.filter),
                session.sort.next(),
                session.search.clone(),
            );
        }
        SlotAction::OpenColors => {
            if !perms.has_permission("chattags.colors")
                && !perms.has_permission(&cfg.permissions.admin)
            {
                let _ = Player::new(viewer).send(to_text(&cfg.messages.no_permission));
                play_tags_sound(&bundle, viewer, "tag-no-permission");
                return;
            }
            play_tags_sound(&bundle, viewer, "open-to-select-color");
            { let st = Arc::clone(state); abi_support::menu::defer_on_player(viewer, move |pctx| { let _ = open_colors_gui(&st, pctx, viewer, target, None); Ok(()) }); }
        }
        SlotAction::BackToTags => {
            play_colors_sound(&bundle, viewer, "back-to-tags");
            let _ = open_tags_gui(
                state,
                ctx,
                viewer,
                target,
                session.page,
                Some(session.filter),
                session.sort,
                session.search.clone(),
            );
        }
        SlotAction::Close(cmd) => {
            match session.kind {
                MenuKind::TagsSelector => play_tags_sound(&bundle, viewer, "close-tags"),
                MenuKind::ColorsSelector => play_colors_sound(&bundle, viewer, "close-colors"),
            }
            state.sessions.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
            if !cmd.is_empty() && !cmd.eq_ignore_ascii_case("none") {
                execute_tag_commands(viewer, &target_name, &[cmd], "", "", "", 0.0);
            }
        }
        SlotAction::ClearTag => {
            let data = state.storage.get_cached(target_std);
            if !data.has_active_tag() {
                let _ = Player::new(viewer).send(to_text(&cfg.messages.tag_not_selected));
                play_tags_sound(&bundle, viewer, "reset-tag-fail");
                return;
            }
            let _ = state.storage.clear_selected_tag(target_std, Some(&target_name));
            let _ = Player::new(viewer).send(to_text(&cfg.messages.tag_cleared));
            play_tags_sound(&bundle, viewer, "reset-tag-success");
            if cfg.close_on_action.clear {
                state.sessions.close(viewer);
                abi_support::menu::defer_close_menu(viewer);
            } else {
                { let st = Arc::clone(state); let pg = session.page; let fl = session.filter; let sr = session.sort; let q = session.search.clone(); abi_support::menu::defer_on_player(viewer, move |pctx| { let _ = open_tags_gui(&st, pctx, viewer, target, pg, Some(fl), sr, q); Ok(()) }); }
            }
        }
        SlotAction::Tag(tag_id) => {
            let Some(tag) = bundle.get_tag(&tag_id).cloned() else {
                return;
            };
            let data = state.storage.get_cached(target_std);
            let unlocked = player_has_tag(&tag, &data, &perms);

            if is_right_click && cfg.preview.enabled {
                let can_preview_global = cfg.permissions.preview.eq_ignore_ascii_case("none")
                    || perms.has_permission(&cfg.permissions.preview)
                    || perms.has_permission(&cfg.permissions.admin);
                if !can_preview_global {
                    let _ = Player::new(viewer).send(to_text(&cfg.messages.preview_no_permission));
                    play_tags_sound(&bundle, viewer, "preview-no-permission");
                    return;
                }
                if !unlocked && !cfg.preview.ignore_permission {
                    let _ = Player::new(viewer)
                        .send(to_text(&cfg.messages.preview_no_permission_for_tag));
                    play_tags_sound(&bundle, viewer, "preview-no-permission-for-tag");
                    return;
                }
                let color_code = bundle.resolve_color_code(&tag, &data.selected_color);
                preview_tag_for_player(&bundle, viewer, &target_name, &tag, &color_code);
                play_tags_sound(&bundle, viewer, "preview");
                if cfg.close_on_action.preview_tag {
                    state.sessions.close(viewer);
                    abi_support::menu::defer_close_menu(viewer);
                }
                return;
            }

            if !unlocked {
                if tag.is_purchasable() {
                    match economy::charge_for_tag(Some(ctx), target, &tag) {
                        PurchaseOutcome::Ok => {
                            let _ = state.storage.add_purchased_tag(
                                target_std,
                                Some(&target_name),
                                &tag.id,
                            );
                            let color_code = bundle.resolve_color_code(&tag, &data.selected_color);
                            let rendered = apply_tag_color(&tag.tag, &color_code);
                            let rendered_name = apply_tag_color(&tag.displayname, &color_code);
                            let msg = cfg
                                .messages
                                .tag_purchased
                                .replace("{PRICE}", &format_price(tag.price))
                                .replace("{TAG}", &rendered)
                                .replace("{TAG_NAME}", &rendered_name);
                            let _ = Player::new(viewer).send(to_text(&msg));
                            execute_tag_commands(
                                target,
                                &target_name,
                                &tag.purchase_commands,
                                &tag.id,
                                &rendered,
                                &rendered_name,
                                tag.price,
                            );
                            play_tags_sound(&bundle, viewer, "purchased");
                            // Equip immediately after purchase
                            equip_tag_for_player(
                                state,
                                ctx,
                                &bundle,
                                viewer,
                                target,
                                &target_name,
                                &tag,
                                session,
                                false,
                            );
                        }
                        PurchaseOutcome::InsufficientFunds => {
                            let msg = tag
                                .not_enough_money_message
                                .replace("{PRICE}", &format_price(tag.price));
                            let _ = Player::new(viewer).send(to_text(&msg));
                            play_tags_sound(&bundle, viewer, "not-enough-money");
                        }
                        PurchaseOutcome::Unavailable => {
                            let _ = Player::new(viewer)
                                .send(to_text(&cfg.messages.currency_not_available));
                            play_tags_sound(&bundle, viewer, "currency-not-available");
                        }
                    }
                    return;
                }
                let _ = Player::new(viewer).send(to_text(&tag.no_permission_message));
                play_tags_sound(&bundle, viewer, "tag-no-permission");
                return;
            }

            // Already selected? Shift-click on dyeable opens colors GUI.
            if data.selected_tag.eq_ignore_ascii_case(&tag.id) {
                if tag.dyeable
                    && is_shift_click
                    && (perms.has_permission("chattags.colors")
                        || perms.has_permission(&cfg.permissions.admin))
                {
                    play_tags_sound(&bundle, viewer, "open-to-select-color");
                    { let st = Arc::clone(state); let tid = tag.id.clone(); abi_support::menu::defer_on_player(viewer, move |pctx| { let _ = open_colors_gui(&st, pctx, viewer, target, Some(tid)); Ok(()) }); }
                    return;
                }
                let _ = Player::new(viewer).send(to_text(&cfg.messages.already_selected));
                play_tags_sound(&bundle, viewer, "already-selected");
                return;
            }

            let open_colors_after = tag.dyeable
                && is_shift_click
                && (perms.has_permission("chattags.colors")
                    || perms.has_permission(&cfg.permissions.admin));
            equip_tag_for_player(
                state,
                ctx,
                &bundle,
                viewer,
                target,
                &target_name,
                &tag,
                session,
                open_colors_after,
            );
        }
        SlotAction::Color(color_id) => {
            let Some(color_def) = bundle.get_color(&color_id).cloned() else {
                return;
            };
            let unlocked = player_has_color(&color_def, &perms);

            if is_right_click && cfg.preview.enabled {
                let data = state.storage.get_cached(target_std);
                let tag_id = session
                    .pending_tag_for_color
                    .as_deref()
                    .unwrap_or(&data.selected_tag);
                if let Some(tag) = bundle.get_tag(tag_id) {
                    let code = bundle.resolve_color_code(tag, &color_def.id);
                    preview_tag_for_player(&bundle, viewer, &target_name, tag, &code);
                    play_tags_sound(&bundle, viewer, "preview");
                }
                if cfg.close_on_action.preview_color {
                    state.sessions.close(viewer);
                    abi_support::menu::defer_close_menu(viewer);
                }
                return;
            }

            if !unlocked {
                let _ = Player::new(viewer).send(to_text(&color_def.no_permission_message));
                play_colors_sound(&bundle, viewer, "color-no-permission");
                return;
            }

            let _ = state
                .storage
                .set_selected_color(target_std, Some(&target_name), &color_def.id);
            if let Some(ref pending_id) = session.pending_tag_for_color
                && let Some(tag) = bundle.get_tag(pending_id)
            {
                let _ = state.storage.set_selected_tag(
                    target_std,
                    Some(&target_name),
                    &tag.id,
                    Some(&color_def.id),
                );
            }
            let updated = state.storage.get_cached(target_std);
            let preview = render_active_tag(&bundle, &updated).unwrap_or_else(|| color_def.name.clone());
            let _ = Player::new(viewer).send(to_text(&format!(
                "&aTag color set to {}&a! &7({preview}&7)",
                color_def.name
            )));
            play_colors_sound(&bundle, viewer, "selected");

            if cfg.close_on_action.select_color {
                state.sessions.close(viewer);
                abi_support::menu::defer_close_menu(viewer);
            } else {
                { let st = Arc::clone(state); abi_support::menu::defer_on_player(viewer, move |pctx| { let _ = open_colors_gui(&st, pctx, viewer, target, None); Ok(()) }); }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn equip_tag_for_player(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    bundle: &LoadedBundle,
    viewer: Uuid,
    target: Uuid,
    target_name: &str,
    tag: &TagDef,
    session: &TagMenuSession,
    open_colors_after: bool,
) {
    let target_std = StdUuid::from_bytes(uuid_to_bytes(target));
    let data = state.storage.get_cached(target_std);
    let color_code = bundle.resolve_color_code(tag, &data.selected_color);
    let rendered = apply_tag_color(&tag.tag, &color_code);
    let rendered_name = apply_tag_color(&tag.displayname, &color_code);

    execute_tag_commands(
        target,
        target_name,
        &tag.select_commands.pre,
        &tag.id,
        &rendered,
        &rendered_name,
        tag.price,
    );
    let _ = state
        .storage
        .set_selected_tag(target_std, Some(target_name), &tag.id, None);
    execute_tag_commands(
        target,
        target_name,
        &tag.select_commands.post,
        &tag.id,
        &rendered,
        &rendered_name,
        tag.price,
    );

    let msg = bundle
        .config
        .messages
        .tag_selected
        .replace("{TAG}", &rendered)
        .replace("{TAG_NAME}", &rendered_name);
    let _ = Player::new(viewer).send(to_text(&msg));
    play_tags_sound(bundle, viewer, "selected");

    if open_colors_after {
        { let st = Arc::clone(state); abi_support::menu::defer_on_player(viewer, move |pctx| { let _ = open_colors_gui(&st, pctx, viewer, target, None); Ok(()) }); }
    } else if bundle.config.close_on_action.select {
        state.sessions.close(viewer);
        abi_support::menu::defer_close_menu(viewer);
    } else {
        let _ = open_tags_gui(
            state,
            ctx,
            viewer,
            target,
            session.page,
            Some(session.filter),
            session.sort,
            session.search.clone(),
        );
    }
}

/// Sends tag preview (Title/Subtitle + Chat lines) to `viewer`.
pub fn preview_tag_for_player(
    bundle: &LoadedBundle,
    viewer: Uuid,
    player_name: &str,
    tag: &TagDef,
    color_code: &str,
) {
    let cfg = &bundle.config;
    let rendered_tag = apply_tag_color(&tag.tag, color_code);
    let rendered_rec = apply_tag_color(&tag.recognition_title, color_code);
    let fmt = |s: &str| {
        let replaced = s
            .replace("{PLAYER}", player_name)
            .replace("{TAG}", &rendered_tag)
            .replace("{RECOGNITION-TITLE}", &rendered_rec);
        services::resolve_placeholders(Some(viewer), &replaced).unwrap_or(replaced)
    };

    if cfg.preview.title {
        let title_str = fmt(&cfg.messages.preview_title);
        let sub_str = fmt(&cfg.messages.preview_subtitle);
        if !title_str.is_empty() || !sub_str.is_empty() {
            let _ = Player::new(viewer).title(&to_text(&title_str), &to_text(&sub_str), 10, 50, 10);
        }
    }

    if cfg.preview.chat {
        for line in &cfg.messages.preview_chat {
            let resolved = fmt(line);
            if !resolved.is_empty() {
                let _ = Player::new(viewer).send(to_text(&resolved));
            }
        }
    }
}

/// Executes AlonsoTags command modifier strings (`[MESSAGE]`, `[CONSOLE]`, `[BROADCAST]`,
/// `[SOUND]`, `[ACTIONBAR]`, `[TITLE]`, or plain console command).
pub fn execute_tag_commands(
    player: Uuid,
    player_name: &str,
    commands: &[String],
    tag_id: &str,
    rendered_tag: &str,
    rendered_name: &str,
    price: f64,
) {
    let price_str = format_price(price);
    for raw in commands {
        let substituted = raw
            .replace("{PLAYER}", player_name)
            .replace("%player%", player_name)
            .replace("{TAG_ID}", tag_id)
            .replace("{TAG}", rendered_tag)
            .replace("{TAG_NAME}", rendered_name)
            .replace("{PRICE}", &price_str);
        let trimmed = substituted.trim();
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("[MESSAGE]") {
            let body = trimmed[9..].trim_start();
            let _ = Player::new(player).send(to_text(body));
        } else if upper.starts_with("[BROADCAST]") {
            let body = trimmed[11..].trim_start();
            let txt = to_text(body);
            if let Ok(players) = Player::online() {
                for p in players {
                    let _ = p.send(txt.clone());
                }
            }
        } else if upper.starts_with("[ACTIONBAR]") {
            let body = trimmed[11..].trim_start();
            let _ = Player::new(player).action_bar(to_text(body));
        } else if upper.starts_with("[TITLE]") {
            let body = trimmed[7..].trim_start();
            let (t, sub) = body.split_once(';').unwrap_or((body, ""));
            let _ = Player::new(player).title(&to_text(t), &to_text(sub), 10, 40, 10);
        } else if upper.starts_with("[SOUND]") {
            let body = trimmed[7..].trim();
            play_sound_raw(player, body);
        } else if upper.starts_with("[CONSOLE]") {
            let cmd = trimmed[9..].trim().trim_start_matches('/');
            if !cmd.is_empty() {
                let _ = soulshale_plugin::run_console(cmd);
            }
        } else if upper.starts_with("[PLAYER]") {
            let cmd = trimmed[8..].trim().trim_start_matches('/');
            if !cmd.is_empty() {
                let _ = soulshale_plugin::run_console(&format!("execute as {player_name} run {cmd}"));
            }
        } else {
            let cmd = trimmed.trim_start_matches('/');
            if !cmd.is_empty() {
                let _ = soulshale_plugin::run_console(cmd);
            }
        }
    }
}

fn play_tags_sound(bundle: &LoadedBundle, player: Uuid, key: &str) {
    if let Some(spec) = bundle.config.sounds.tags_menu.get(key) {
        play_sound_raw(player, spec);
    }
}

fn play_colors_sound(bundle: &LoadedBundle, player: Uuid, key: &str) {
    if let Some(spec) = bundle.config.sounds.colors_menu.get(key) {
        play_sound_raw(player, spec);
    }
}

fn play_sound_raw(player: Uuid, raw_spec: &str) {
    let Some((sound_id, volume, pitch)) = parse_sound_spec(raw_spec) else {
        return;
    };
    let pos = Player::new(player)
        .position()
        .map(|p| p.pos)
        .unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
    let _ = Player::new(player).sound(&sound_id, sound_source::MASTER, pos, volume, pitch);
}

/// Resolves the folder name of `world`, if available.
pub fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: host string slice is valid for the duration of the `info` callback.
        let s = unsafe {
            if info.folder.len == 0 || info.folder.ptr.is_null() {
                ""
            } else {
                std::str::from_utf8(std::slice::from_raw_parts(info.folder.ptr, info.folder.len))
                    .unwrap_or("")
            }
        };
        if !s.is_empty() {
            name = Some(s.to_owned());
        }
    });
    name
}
