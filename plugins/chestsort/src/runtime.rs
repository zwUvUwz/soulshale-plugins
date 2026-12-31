//! Live Soulshale runtime for `chestsort`: container & player-inventory sorting, hotkey triggers,
//! interactive Settings GUI from `gui.yml` via [`OpenMenuTracker`], and per-player SQLite WAL
//! preference caching.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::i18n::I18n;
use abi_support::menu::{OpenMenuTracker, PlayerKey};
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::abi::inventories::holder;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Menu, Player, Uuid, World, event, raw};

use crate::config::{GuiItemSpec, GuiSlotEntry, GuiToggleKind, LoadedBundle, SortTime};
use crate::sorter::{SortItem, guess_is_block, merge_and_sort};
use crate::storage::{ChestSortDb, PlayerSettings};
use crate::text::{strip_colors, to_text};

/// Permission to sort containers (auto-sort or hotkeys).
pub const PERM_USE: &str = "chestsort.use";
/// Permission to sort player inventory.
pub const PERM_USE_INV: &str = "chestsort.use.inventory";
/// Permission for automatic sorting.
pub const PERM_AUTOMATIC: &str = "chestsort.automatic";
/// Permission for middle-click hotkey.
pub const PERM_HK_MIDDLE: &str = "chestsort.hotkey.middleclick";
/// Permission for shift-click hotkey.
pub const PERM_HK_SHIFT: &str = "chestsort.hotkey.shiftclick";
/// Permission for double-click hotkey.
pub const PERM_HK_DOUBLE: &str = "chestsort.hotkey.doubleclick";
/// Permission for shift-right-click hotkey.
pub const PERM_HK_SHIFT_RIGHT: &str = "chestsort.hotkey.shiftrightclick";
/// Permission for fill-chest (left-click outside) hotkey.
pub const PERM_HK_LEFT: &str = "chestsort.hotkey.leftclick";
/// Permission for empty-chest (right-click outside) hotkey.
pub const PERM_HK_RIGHT: &str = "chestsort.hotkey.rightclick";
/// Permission for left-clicking container block outside.
pub const PERM_HK_OUTSIDE: &str = "chestsort.hotkey.outside";
/// Permission for admin subcommands.
pub const PERM_ADMIN: &str = "chestsort.admin";
/// Permission to reload configs.
pub const PERM_RELOAD: &str = "chestsort.reload";

/// Session marker stored in [`OpenMenuTracker`] for the Settings GUI.
#[derive(Clone, Debug)]
pub struct SettingsMenuSession {
    /// Menu row count (1..=6).
    pub rows: u32,
}

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Shared concurrent runtime state owned by [`crate::ChestSort`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/chestsort`).
    pub data_dir: PathBuf,
    /// Multi-language message catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Hot-reloadable configuration bundle (`config.yml`, `gui.yml`, `categories/*.txt`).
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Active settings GUI sessions keyed by player UUID.
    pub sessions: OpenMenuTracker<SettingsMenuSession>,
    /// In-memory cache of player settings.
    settings_cache: RwLock<HashMap<PlayerKey, PlayerSettings>>,
    /// Players who have already been shown the chest-sorting hint.
    hinted_players: Mutex<HashSet<PlayerKey>>,
    /// Last hotkey timestamp per player for cooldown enforcement.
    last_hotkey: Mutex<HashMap<PlayerKey, Instant>>,
    /// Optional SQLite WAL database for persistent preferences.
    pub db: Option<ChestSortDb>,
}

impl RuntimeState {
    /// Creates runtime state loading from sibling `../ChestSort/` (if present) or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let i18n = Arc::new(I18n::load(
            &data_dir,
            "vi",
            &[("en", EN_YML), ("vi", VI_YML)],
        ));
        let db = match ChestSortDb::open(&data_dir) {
            Ok(d) => Some(d),
            Err(err) => {
                soulshale_plugin::warn!("chestsort failed to open chestsort.db: {err}");
                None
            }
        };
        Self {
            data_dir,
            i18n,
            bundle: RwLock::new(bundle),
            sessions: OpenMenuTracker::new(),
            settings_cache: RwLock::new(HashMap::new()),
            hinted_players: Mutex::new(HashSet::new()),
            last_hotkey: Mutex::new(HashMap::new()),
            db,
        }
    }

    /// Snapshot of current loaded bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml`, `gui.yml`, and `categories/*.txt` from disk.
    pub fn reload(&self) -> Arc<LoadedBundle> {
        self.i18n.reload();
        let cfg_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        *self.bundle.write() = Arc::clone(&fresh);
        fresh
    }

    /// Returns effective [`PlayerSettings`] for `player`, loading from SQLite or defaults.
    #[must_use]
    pub fn settings_for(&self, player: Uuid) -> PlayerSettings {
        let key = PlayerKey::from(player);
        if let Some(cached) = self.settings_cache.read().get(&key).cloned() {
            return cached;
        }
        let hex = uuid_hex(player);
        let loaded = self
            .db
            .as_ref()
            .and_then(|d| d.get(&hex).ok().flatten())
            .unwrap_or_else(|| PlayerSettings::from_defaults(&self.bundle().config));
        self.settings_cache.write().insert(key, loaded.clone());
        loaded
    }

    /// Updates and persists [`PlayerSettings`] for `player`.
    pub fn save_settings(&self, player: Uuid, settings: PlayerSettings) {
        let key = PlayerKey::from(player);
        self.settings_cache.write().insert(key, settings.clone());
        if let Some(ref db) = self.db {
            let hex = uuid_hex(player);
            if let Err(err) = db.upsert(&hex, &settings) {
                soulshale_plugin::warn!("chestsort failed to save settings for {hex}: {err}");
            }
        }
    }

    /// Clears all saved player preferences (`/sort resetplayersettings`).
    pub fn reset_all_settings(&self) -> usize {
        self.settings_cache.write().clear();
        self.db
            .as_ref()
            .and_then(|d| d.clear_all().ok())
            .unwrap_or(0)
    }

    /// Returns number of persisted player rows in SQLite.
    #[must_use]
    pub fn saved_player_count(&self) -> usize {
        self.db
            .as_ref()
            .and_then(|d| d.count().ok())
            .unwrap_or(0)
    }

    /// Checks and records hotkey cooldown; returns `true` when the hotkey may fire.
    fn try_consume_hotkey_cooldown(&self, player: Uuid, cooldown_ms: u64) -> bool {
        if cooldown_ms == 0 {
            return true;
        }
        let key = PlayerKey::from(player);
        let now = Instant::now();
        let mut guard = self.last_hotkey.lock();
        if let Some(prev) = guard.get(&key)
            && now.duration_since(*prev) < Duration::from_millis(cooldown_ms)
        {
            return false;
        }
        guard.insert(key, now);
        true
    }
}

/// Checks permission honoring `config.use_permissions`.
#[must_use]
pub fn has_perm(bundle: &LoadedBundle, player: Uuid, perm: &str) -> bool {
    if !bundle.config.use_permissions {
        return true;
    }
    Player::new(player).has_permission(perm).unwrap_or(false)
}

/// Checks whether `player` has permission to toggle a specific GUI item.
#[must_use]
pub fn permitted_for_toggle(bundle: &LoadedBundle, player: Uuid, kind: GuiToggleKind) -> bool {
    match kind {
        GuiToggleKind::AutoSorting => {
            bundle.config.allow_automatic_sorting
                && has_perm(bundle, player, PERM_USE)
                && has_perm(bundle, player, PERM_AUTOMATIC)
        }
        GuiToggleKind::AutoInvSorting => {
            bundle.config.allow_automatic_inventory_sorting
                && has_perm(bundle, player, PERM_USE_INV)
                && has_perm(bundle, player, PERM_AUTOMATIC)
        }
        GuiToggleKind::ShiftClick => {
            bundle.config.allow_sorting_hotkeys && has_perm(bundle, player, PERM_HK_SHIFT)
        }
        GuiToggleKind::MiddleClick => {
            bundle.config.allow_sorting_hotkeys && has_perm(bundle, player, PERM_HK_MIDDLE)
        }
        GuiToggleKind::DoubleClick => {
            bundle.config.allow_sorting_hotkeys && has_perm(bundle, player, PERM_HK_DOUBLE)
        }
        GuiToggleKind::ShiftRightClick => {
            bundle.config.allow_sorting_hotkeys && has_perm(bundle, player, PERM_HK_SHIFT_RIGHT)
        }
        GuiToggleKind::Outside => {
            bundle.config.allow_left_click_to_sort && has_perm(bundle, player, PERM_HK_OUTSIDE)
        }
        GuiToggleKind::LeftClick => {
            bundle.config.allow_additional_hotkeys && has_perm(bundle, player, PERM_HK_LEFT)
        }
        GuiToggleKind::RightClick => {
            bundle.config.allow_additional_hotkeys && has_perm(bundle, player, PERM_HK_RIGHT)
        }
    }
}

/// Opens the interactive ChestSort Settings GUI built from `gui.yml`.
pub fn open_settings_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, player: Uuid) -> bool {
    let bundle = state.bundle();
    if !bundle.config.allow_gui {
        let mut s = state.settings_for(player);
        s.sorting_enabled = !s.sorting_enabled;
        let msg = if s.sorting_enabled {
            &bundle.config.messages.sorting_enabled
        } else {
            &bundle.config.messages.sorting_disabled
        };
        state.save_settings(player, s);
        let _ = Player::new(player).send(to_text(msg));
        return true;
    }

    let settings = state.settings_for(player);
    let rows = ((bundle.gui.size / 9) as u32).clamp(1, 6);
    let mut menu = Menu::chest(rows, to_text(&bundle.gui.title));

    for (&slot, entry) in &bundle.gui.slots {
        if slot >= bundle.gui.size {
            continue;
        }
        let spec = match entry {
            GuiSlotEntry::Static(s) => s.clone(),
            GuiSlotEntry::Toggle(kind) => {
                let enabled = settings.get_toggle(*kind);
                let permitted = permitted_for_toggle(&bundle, player, *kind);
                bundle.gui.toggle_item(*kind, enabled, permitted)
            }
        };
        if let Some(item) = build_gui_item(&spec) {
            menu = menu.set(slot as u32, item);
        }
    }

    match ctx.player(player).open(&menu) {
        Ok(container_id) => {
            let menu_type = format!("minecraft:generic_9x{rows}");
            state.sessions.open(
                player,
                container_id,
                "chestsort_settings",
                menu_type,
                SettingsMenuSession { rows },
            );
            true
        }
        Err(err) => {
            soulshale_plugin::warn!("chestsort failed to open settings GUI: {err}");
            false
        }
    }
}

fn build_gui_item(spec: &GuiItemSpec) -> Option<ItemStack> {
    let item_id = if spec.material.contains(':') {
        spec.material.clone()
    } else {
        format!("minecraft:{}", spec.material)
    };
    let stack = ItemStack::of(&item_id, spec.amount).ok()?;
    let mut meta = ItemMeta::new().name(to_text(&spec.display_name));
    if !spec.lore.is_empty() {
        let lore_lines: Vec<Text> = spec.lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lore_lines);
    }
    let _ = stack.apply(&meta);
    if let Some(cmd) = spec.custom_model_data {
        let _ = stack.set_component(
            "minecraft:custom_model_data",
            &format!("{{floats:[{cmd}.0f]}}"),
        );
    }
    Some(stack)
}

/// Refreshes a single toggle slot inside an already-open settings GUI.
fn refresh_toggle_slot(
    bundle: &LoadedBundle,
    ctx: &Ctx<'_>,
    player: Uuid,
    slot: usize,
    kind: GuiToggleKind,
    enabled: bool,
    permitted: bool,
) {
    let spec = bundle.gui.toggle_item(kind, enabled, permitted);
    if let Some(item) = build_gui_item(&spec) {
        let _ = ctx.player(player).menu().set_slot(slot as u32, &item);
    }
}

/// Builds a Soulshale `ENTITY` holder for a player's inventory.
fn player_inv_holder(player: Uuid) -> soulshale_plugin::abi::inventories::Holder {
    soulshale_plugin::abi::inventories::Holder {
        size: soulshale_plugin::abi::size_of::<soulshale_plugin::abi::inventories::Holder>(),
        kind: holder::ENTITY,
        entity: player,
        world: WorldHandle {
            index: 0,
            generation: 0,
        },
        pos: BlockPos { x: 0, y: 0, z: 0 },
        container: 0,
    }
}

/// Returns the world folder name for a loaded world handle.
#[must_use]
pub fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: host string pointer/len is valid for the duration of the `info` callback.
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

fn is_player_world_disabled(bundle: &LoadedBundle, player: Uuid) -> bool {
    let Ok(info) = Player::new(player).info() else {
        return false;
    };
    world_folder_name(info.world).is_some_and(|w| bundle.config.is_world_disabled(&w))
}

/// Converts a live [`ItemStack`] into a [`SortItem`] carrying its SNBT payload for lossless rewrite.
fn stack_to_sort_item(stack: &ItemStack) -> Option<SortItem<String>> {
    if stack.is_empty() {
        return None;
    }
    let id = stack.kind().ok()?.name().ok()?;
    let count = stack.count().unwrap_or(1).max(1);
    let max_stack = stack
        .component("minecraft:max_stack_size")
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or_else(|| default_max_stack(&id));
    let snbt = stack.to_snbt().ok()?;
    let norm = id
        .strip_prefix("minecraft:")
        .unwrap_or(&id)
        .to_ascii_lowercase();
    let custom_name = stack
        .component("minecraft:custom_name")
        .ok()
        .map(|s| strip_colors(&s))
        .unwrap_or_default();
    let lore = stack
        .component("minecraft:lore")
        .ok()
        .map(|s| strip_colors(&s))
        .unwrap_or_default();
    let damage = stack
        .component("minecraft:damage")
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .unwrap_or(0);
    // Items with distinct components beyond count (custom name, lore, enchantments,
    // custom_data/PDC, custom_model_data, etc.) must NEVER merge blindly.
    // Canonical merge key = full SNBT with the top-level `count` field stripped.
    let merge_key = if max_stack > 1 {
        canonical_merge_key(&snbt)
    } else {
        snbt.clone()
    };

    Some(SortItem {
        payload: snbt,
        is_block: guess_is_block(&norm),
        material_id: norm,
        count,
        max_stack,
        custom_name,
        lore,
        damage,
        merge_key,
    })
}

/// Strips top-level `count:<num>[bBsSlL]` from an SNBT item compound so two stacks
/// with identical components (including `minecraft:custom_data`/PDC, `custom_model_data`,
/// `attribute_modifiers`, `written_book_content`, `bundle_contents`, etc.) share the exact
/// same merge key, while ANY difference in any component prevents merging/duping.
#[must_use]
pub fn canonical_merge_key(snbt: &str) -> String {
    let trimmed = snbt.trim();
    let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return trimmed.to_owned();
    };
    let mut parts = Vec::new();
    let mut depth: i32 = 0;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '{' | '[' => depth += 1,
            '}' | ']' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                let seg = inner[start..idx].trim();
                if !is_count_field(seg) {
                    parts.push(seg);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() && !is_count_field(tail) {
        parts.push(tail);
    }
    parts.sort_unstable();
    parts.join(",")
}

fn is_count_field(seg: &str) -> bool {
    let Some((k, _)) = seg.split_once(':') else {
        return false;
    };
    matches!(k.trim().trim_matches('"').trim_matches('\''), "count" | "Count")
}

/// Writes a sorted list of [`SortItem`]s back into a range of slots inside an [`ENTITY`] holder.
/// Aborts with zero mutation if any slot read, `to_snbt`, `from_snbt`, or count conservation fails.
fn sort_entity_slot_range(
    state: &RuntimeState,
    ctx: &Ctx<'_>,
    player: Uuid,
    slot_start: u32,
    slot_count: usize,
) -> bool {
    if slot_count == 0 {
        return false;
    }
    let h = player_inv_holder(player);
    let mut handles = vec![soulshale_plugin::abi::item_stack::EMPTY; slot_count];
    if raw::inventories::slots(ctx, &h, slot_start, &mut handles).is_err() {
        return false;
    }
    let mut items = Vec::new();
    let mut total_in: u64 = 0;
    for handle in handles {
        let stack = ItemStack::from_handle(handle);
        if stack.is_empty() {
            continue;
        }
        let Some(si) = stack_to_sort_item(&stack) else {
            // Abort entire sort rather than silently deleting unreadable item.
            soulshale_plugin::warn!("chestsort: aborting inventory sort (unreadable slot item)");
            return false;
        };
        total_in = total_in.saturating_add(u64::from(si.count));
        items.push(si);
    }
    if items.is_empty() {
        return false;
    }
    let bundle = state.bundle();
    let sorted = merge_and_sort(items, &bundle.categories, &bundle.config.sorting_method);
    if sorted.len() > slot_count {
        soulshale_plugin::warn!("chestsort: aborting inventory sort (overflow)");
        return false;
    }
    let total_out: u64 = sorted.iter().map(|si| u64::from(si.count)).sum();
    if total_out != total_in {
        soulshale_plugin::warn!("chestsort: aborting inventory sort (count mismatch {total_out} != {total_in})");
        return false;
    }

    // Materialize ALL replacement stacks before touching any slot so a `from_snbt` error cannot wipe items.
    let mut out_stacks: Vec<ItemStack> = Vec::with_capacity(sorted.len());
    for si in sorted {
        let Ok(stack) = ItemStack::from_snbt(&si.payload) else {
            soulshale_plugin::warn!("chestsort: aborting inventory sort (from_snbt failed)");
            return false;
        };
        if stack.set_count(si.count).is_err() {
            soulshale_plugin::warn!("chestsort: aborting inventory sort (set_count failed)");
            return false;
        }
        out_stacks.push(stack);
    }

    let mut out_handles = vec![soulshale_plugin::abi::item_stack::EMPTY; slot_count];
    for (idx, stack) in out_stacks.iter().enumerate() {
        out_handles[idx] = stack.handle();
    }
    raw::inventories::set_slots(ctx, &h, slot_start, &out_handles).is_ok()
}

/// Sorts a player's main inventory (`9..=35`), hotbar (`0..=8`), or both.
pub fn sort_player_inventory(
    state: &RuntimeState,
    ctx: &Ctx<'_>,
    player: Uuid,
    include_main: bool,
    include_hotbar: bool,
) -> bool {
    let mut changed = false;
    if include_main {
        changed |= sort_entity_slot_range(state, ctx, player, 9, 27);
    }
    if include_hotbar {
        changed |= sort_entity_slot_range(state, ctx, player, 0, 9);
    }
    changed
}

/// Sorts the top container slots of the player's currently open menu.
/// Aborts with zero mutation if any slot read, `to_snbt`, `from_snbt`, or count conservation fails.
pub fn sort_open_container_menu(
    state: &RuntimeState,
    ctx: &Ctx<'_>,
    player: Uuid,
    menu_type: &str,
) -> bool {
    let Some(top_slots) = container_top_slots(menu_type) else {
        return false;
    };
    let menu = ctx.player(player).menu();
    let mut items = Vec::new();
    let mut total_in: u64 = 0;
    for slot in 0..top_slots as u32 {
        let Ok(stack) = menu.slot(slot) else {
            soulshale_plugin::warn!("chestsort: aborting container sort (slot {slot} read failed)");
            return false;
        };
        if stack.is_empty() {
            continue;
        }
        let Some(si) = stack_to_sort_item(&stack) else {
            soulshale_plugin::warn!("chestsort: aborting container sort (slot {slot} unreadable)");
            return false;
        };
        total_in = total_in.saturating_add(u64::from(si.count));
        items.push(si);
    }
    if items.is_empty() {
        return false;
    }
    let bundle = state.bundle();
    let sorted = merge_and_sort(items, &bundle.categories, &bundle.config.sorting_method);
    if sorted.len() > top_slots {
        soulshale_plugin::warn!("chestsort: aborting container sort (overflow)");
        return false;
    }
    let total_out: u64 = sorted.iter().map(|si| u64::from(si.count)).sum();
    if total_out != total_in {
        soulshale_plugin::warn!("chestsort: aborting container sort (count mismatch {total_out} != {total_in})");
        return false;
    }

    let mut out_stacks: Vec<ItemStack> = Vec::with_capacity(sorted.len());
    for si in sorted {
        let Ok(stack) = ItemStack::from_snbt(&si.payload) else {
            soulshale_plugin::warn!("chestsort: aborting container sort (from_snbt failed)");
            return false;
        };
        if stack.set_count(si.count).is_err() {
            soulshale_plugin::warn!("chestsort: aborting container sort (set_count failed)");
            return false;
        }
        out_stacks.push(stack);
    }

    let air = match ItemStack::of("minecraft:air", 1) {
        Ok(a) => a,
        Err(_) => return false,
    };
    for slot in 0..top_slots {
        if let Some(stack) = out_stacks.get(slot) {
            if let Err(err) = menu.set_slot(slot as u32, stack) {
                soulshale_plugin::warn!("chestsort: container set_slot({slot}) failed: {err}");
            }
        } else if let Err(err) = menu.set_slot(slot as u32, &air) {
            soulshale_plugin::warn!("chestsort: container clear slot({slot}) failed: {err}");
        }
    }
    true
}

/// Returns the sortable top slot count for standard Vanilla storage containers.
#[must_use]
pub fn container_top_slots(menu_type: &str) -> Option<usize> {
    match menu_type {
        "minecraft:generic_9x1" => Some(9),
        "minecraft:generic_9x2" => Some(18),
        "minecraft:generic_9x3" | "minecraft:shulker_box" => Some(27),
        "minecraft:generic_9x4" => Some(36),
        "minecraft:generic_9x5" => Some(45),
        "minecraft:generic_9x6" => Some(54),
        "minecraft:generic_3x3" => Some(9),
        "minecraft:hopper" => Some(5),
        _ => None,
    }
}

/// Returns `true` when `menu_type` is allowed to be sorted automatically.
fn is_sortable_container_type(menu_type: &str) -> bool {
    container_top_slots(menu_type).is_some()
}

/// Standard Vanilla max stack size fallback when `minecraft:max_stack_size` is absent.
#[must_use]
fn default_max_stack(item_id: &str) -> u32 {
    let norm = item_id
        .strip_prefix("minecraft:")
        .unwrap_or(item_id)
        .to_ascii_lowercase();
    if matches!(
        norm.as_str(),
        "ender_pearl" | "snowball" | "egg" | "bucket" | "honey_bottle"
    ) || norm.ends_with("_sign")
        || norm.ends_with("_hanging_sign")
        || norm.ends_with("_banner")
    {
        return 16;
    }
    if matches!(
        norm.as_str(),
        "bow"
            | "crossbow"
            | "trident"
            | "shield"
            | "elytra"
            | "fishing_rod"
            | "flint_and_steel"
            | "shears"
            | "totem_of_undying"
            | "saddle"
            | "enchanted_book"
            | "writable_book"
            | "written_book"
            | "potion"
            | "splash_potion"
            | "lingering_potion"
            | "water_bucket"
            | "lava_bucket"
            | "milk_bucket"
            | "powder_snow_bucket"
            | "spyglass"
            | "recovery_compass"
            | "mace"
            | "brush"
            | "bundle"
            | "goat_horn"
            | "filled_map"
            | "ominous_bottle"
            | "cake"
            | "mushroom_stew"
            | "rabbit_stew"
            | "beetroot_soup"
            | "suspicious_stew"
    ) || norm.ends_with("_sword")
        || norm.ends_with("_pickaxe")
        || norm.ends_with("_axe")
        || norm.ends_with("_shovel")
        || norm.ends_with("_hoe")
        || norm.ends_with("_helmet")
        || norm.ends_with("_chestplate")
        || norm.ends_with("_leggings")
        || norm.ends_with("_boots")
        || norm.ends_with("_horse_armor")
        || norm.ends_with("_boat")
        || norm.ends_with("_raft")
        || norm.ends_with("_minecart")
        || norm.ends_with("_bed")
        || norm.ends_with("_shulker_box")
        || norm.starts_with("music_disc_")
    {
        return 1;
    }
    64
}

/// Formats a [`Uuid`] as 32 lowercase hex characters.
#[must_use]
pub fn uuid_hex(u: Uuid) -> String {
    format!("{:016x}{:016x}", u.hi, u.lo)
}

fn maybe_send_hint(state: &RuntimeState, bundle: &LoadedBundle, player: Uuid, enabled: bool) {
    let key = PlayerKey::from(player);
    let mut hinted = state.hinted_players.lock();
    if hinted.contains(&key) {
        return;
    }
    if !enabled && bundle.config.show_message_when_using_chest {
        hinted.insert(key);
        let _ = Player::new(player).send(to_text(&bundle.config.messages.when_using_chest));
    } else if enabled && bundle.config.show_message_when_using_chest_and_sorting_is_enabled {
        hinted.insert(key);
        let _ = Player::new(player).send(to_text(&bundle.config.messages.when_using_chest2));
    }
}

/// Registers all event handlers for `chestsort`.
pub fn register_events(load: &mut Load<crate::ChestSort, Concurrent>) -> Result<()> {
    // 1. Auto-sort on container open (when sort-time is open or both) + first-use hint.
    load.on::<event::InventoryOpen>()
        .skip_own()
        .handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN != 0 {
            return Ok(());
        }
        let player = e.player();
        let menu_type = e.menu_type();
        let bundle = plugin.state.bundle();
        if is_player_world_disabled(&bundle, player) {
            return Ok(());
        }
        let settings = plugin.state.settings_for(player);

        if menu_type == "minecraft:inventory" {
            if settings.inv_sorting_enabled
                && bundle.config.allow_automatic_inventory_sorting
                && has_perm(&bundle, player, PERM_USE_INV)
            {
                let _ = sort_player_inventory(&plugin.state, ctx, player, true, false);
            }
            return Ok(());
        }

        if !is_sortable_container_type(menu_type) {
            return Ok(());
        }
        if has_perm(&bundle, player, PERM_USE) {
            maybe_send_hint(&plugin.state, &bundle, player, settings.sorting_enabled);
        }
        if matches!(bundle.config.sort_time, SortTime::Open | SortTime::Both)
            && settings.sorting_enabled
            && bundle.config.allow_automatic_sorting
            && has_perm(&bundle, player, PERM_USE)
        {
            let _ = sort_open_container_menu(&plugin.state, ctx, player, menu_type);
        }
        Ok(())
    })?;

    // 2. Settings GUI click handling + in-inventory sorting hotkeys.
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if plugin
            .state
            .sessions
            .matches_menu_type(e.player(), e.menu_type())
        {
            e.cancel();
        }
        Ok(())
    })?;

    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        let player = e.player();

        // Plugin settings GUI.
        if e.flags() & menu_flag::PLUGIN != 0
            && plugin.state.sessions.matches_menu_type(player, e.menu_type())
        {
            e.cancel();
            let slot = e.slot();
            if slot < 0 {
                return Ok(());
            }
            let bundle = plugin.state.bundle();
            let slot_usize = slot as usize;
            if let Some(kind) = bundle.gui.toggle_at(slot_usize) {
                let permitted = permitted_for_toggle(&bundle, player, kind);
                if permitted {
                    let mut settings = plugin.state.settings_for(player);
                    let next = settings.flip_toggle(kind);
                    plugin.state.save_settings(player, settings);
                    refresh_toggle_slot(&bundle, ctx, player, slot_usize, kind, next, true);
                }
            }
            return Ok(());
        }

        // Ignore other plugin GUIs so we never scramble menus belonging to other plugins.
        if e.flags() & menu_flag::PLUGIN != 0 {
            return Ok(());
        }

        let bundle = plugin.state.bundle();
        if !bundle.config.allow_sorting_hotkeys || is_player_world_disabled(&bundle, player) {
            return Ok(());
        }

        let settings = plugin.state.settings_for(player);
        let slot_empty = e.item().is_empty();
        let click_type = e.click();
        let button = e.button();

        let matched_hotkey = (click_type == click::CLONE
            && settings.middle_click
            && has_perm(&bundle, player, PERM_HK_MIDDLE))
            || (click_type == click::QUICK_MOVE
                && button == 0
                && slot_empty
                && settings.shift_click
                && has_perm(&bundle, player, PERM_HK_SHIFT))
            || (click_type == click::QUICK_MOVE
                && button == 1
                && slot_empty
                && settings.shift_right_click
                && has_perm(&bundle, player, PERM_HK_SHIFT_RIGHT))
            || (click_type == click::PICKUP_ALL
                && slot_empty
                && settings.double_click
                && has_perm(&bundle, player, PERM_HK_DOUBLE));

        if !matched_hotkey {
            return Ok(());
        }
        if !plugin
            .state
            .try_consume_hotkey_cooldown(player, bundle.config.hotkey_cooldown_ms)
        {
            return Ok(());
        }

        let menu_type = e.menu_type();
        if menu_type == "minecraft:inventory" {
            if has_perm(&bundle, player, PERM_USE_INV) {
                e.cancel();
                if sort_player_inventory(&plugin.state, ctx, player, true, false) {
                    let _ = Player::new(player)
                        .send(to_text(&bundle.config.messages.player_inventory_sorted));
                }
            }
        } else if is_sortable_container_type(menu_type) && has_perm(&bundle, player, PERM_USE) {
            e.cancel();
            if sort_open_container_menu(&plugin.state, ctx, player, menu_type) {
                let _ = Player::new(player)
                    .send(to_text(&bundle.config.messages.container_sorted));
            }
        }
        Ok(())
    })?;

    // 3. Auto-sort on close + Settings GUI cleanup.
    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, e| {
        let player = e.player();
        if e.flags() & menu_flag::PLUGIN != 0 {
            let _ = plugin.state.sessions.close_if_container(player, e.container());
            return Ok(());
        }
        let menu_type = e.menu_type();
        if !is_sortable_container_type(menu_type) {
            return Ok(());
        }
        let bundle = plugin.state.bundle();
        if !matches!(bundle.config.sort_time, SortTime::Close | SortTime::Both)
            || !bundle.config.allow_automatic_sorting
            || is_player_world_disabled(&bundle, player)
            || !has_perm(&bundle, player, PERM_USE)
        {
            return Ok(());
        }
        let settings = plugin.state.settings_for(player);
        if settings.sorting_enabled {
            let _ = sort_open_container_menu(&plugin.state, ctx, player, menu_type);
        }
        Ok(())
    })?;

    // 4. Logout cleanup.
    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        let player = e.player();
        plugin.state.sessions.close(player);
        let key = PlayerKey::from(player);
        plugin.state.settings_cache.write().remove(&key);
        plugin.state.last_hotkey.lock().remove(&key);
        if plugin.state.bundle().config.show_message_again_after_logout {
            plugin.state.hinted_players.lock().remove(&key);
        }
        Ok(())
    })?;

    Ok(())
}
