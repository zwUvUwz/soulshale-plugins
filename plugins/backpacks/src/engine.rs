//! Backpack open/close/save engine with `is_open` anti-dupe locking, blacklist filtering,
//! multi-page navigation, and optional death protection.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use abi_support::ffi::uuid_to_bytes;
use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use parking_lot::{Mutex, RwLock};
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ItemStack, Load, Menu, OpenMenu, Player, Uuid, event, raw};
use uuid::Uuid as StdUuid;

use crate::Backpacks;
use crate::config::{BackpackTierConfig, LoadedBundle};
use crate::error::BackpackError;
use crate::items::{build_nav_item, is_backpack_item, read_backpack_tag};
use crate::storage::{BackpackStorage, StoredSlot};
use crate::text::{resolve_conditionals, to_text};

/// Slot index for previous-page button on paginated backpacks (> 54 slots).
const PREV_PAGE_SLOT: usize = 45;
/// Slot index for next-page button on paginated backpacks (> 54 slots).
const NEXT_PAGE_SLOT: usize = 53;

/// Active open-backpack session tracked per player UUID.
#[derive(Clone, Debug)]
pub struct OpenBackpackSession {
    /// Backpack UUID currently locked open by this player.
    pub backpack_uuid: String,
    /// Backpack tier ID.
    pub tier_id: i32,
    /// Zero-based current page index.
    pub page: usize,
    /// Total pages for this tier.
    pub max_pages: usize,
    /// Usable content slots per page (9..=54, or 45 when paginated).
    pub content_slots_per_page: usize,
    /// Full in-memory snapshot of all slots across all pages.
    pub slots: Vec<Option<StoredSlot>>,
}

/// Shared runtime state for `backpacks`.
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/backpacks`).
    pub data_dir: PathBuf,
    /// Multi-language message catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Hot-reloadable configuration & localization bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent SQLite WAL storage.
    pub storage: Arc<BackpackStorage>,
    /// Tracks open plugin menus via `abi_support`.
    pub menus: OpenMenuTracker,
    /// Active backpack sessions keyed by player UUID.
    pub active_sessions: Mutex<HashMap<StdUuid, OpenBackpackSession>>,
    /// Per-player open cooldown timestamps.
    pub cooldowns: Mutex<HashMap<StdUuid, Instant>>,
}

impl RuntimeState {
    /// Returns a cloned Arc to the current configuration bundle.
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }
}

/// Converts a Soulshale ABI `Uuid` into `uuid::Uuid`.
#[must_use]
pub fn to_std_uuid(raw_id: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw_id))
}

/// Checks whether a player holds a permission (or `backpackplus.admin`).
pub fn player_has_perm(player: Uuid, node: &str) -> bool {
    raw::commands::has_permission(player, node).unwrap_or(false)
        || raw::commands::has_permission(player, "backpackplus.admin").unwrap_or(false)
}

/// Checks whether `item_id` is allowed inside the given backpack tier.
pub fn validate_item_for_backpack(
    bundle: &LoadedBundle,
    tier: &BackpackTierConfig,
    stack: &ItemStack,
) -> Result<(), &'static str> {
    if stack.is_empty() {
        return Ok(());
    }
    if is_backpack_item(stack) {
        return Err("blocked-backpack-insert-message");
    }
    let item_id = stack
        .kind()
        .ok()
        .and_then(|k| k.name().ok())
        .unwrap_or_default();
    if bundle.is_item_blocked(&item_id) {
        return Err("blocked-backpack-insert-message");
    }
    if !tier.allows_item(&item_id) {
        return Err("filtered-backpack-item-not-allowed");
    }
    Ok(())
}

/// Opens a backpack by UUID for `viewer`, enforcing `is_open` anti-dupe lock, owner checks,
/// tier permissions, and cooldowns.
pub fn open_backpack(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    backpack_uuid: &str,
    bypass_owner: bool,
    page: usize,
) -> Result<(), String> {
    let bundle = state.bundle();
    let viewer_std = to_std_uuid(viewer);
    let viewer_str = viewer_std.hyphenated().to_string();

    if !bypass_owner && bundle.backpack_cooldown_ms > 0 {
        let cds = state.cooldowns.lock();
        if let Some(last) = cds.get(&viewer_std)
            && last.elapsed() < Duration::from_millis(bundle.backpack_cooldown_ms)
        {
            return Err(bundle
                .messages
                .get("cooldown-message")
                .cloned()
                .unwrap_or_else(|| state.i18n.raw("errors.cooldown")));
        }
    }

    // Close and flush any previous backpack session held by this player first.
    let prev_menu = ctx.player(viewer).menu();
    flush_and_close_session(state, viewer_std, Some(&prev_menu));

    let record = match state.storage.acquire_open_lock(backpack_uuid, &viewer_str) {
        Ok(rec) => rec,
        Err(BackpackError::AlreadyOpen(_)) => {
            return Err(bundle
                .messages
                .get("backpack-is-used-by-another-player")
                .cloned()
                .unwrap_or_else(|| state.i18n.raw("errors.in_use")));
        }
        Err(BackpackError::NotFound(_)) => {
            return Err(bundle
                .messages
                .get("backpack-loading-error")
                .cloned()
                .unwrap_or_else(|| state.i18n.raw("errors.loading_error")));
        }
        Err(e) => return Err(state.i18n.get("errors.db_error", &[("error", &e.to_string())])),
    };

    let Some(tier) = bundle.tier(record.tier).cloned() else {
        let _ = state.storage.release_lock(backpack_uuid);
        let fallback = state.i18n.raw("errors.tier_not_configured");
        return Err(bundle
            .msg("backpack-tier-not-found", &fallback)
            .replace("%tier%", &record.tier.to_string()));
    };

    if !bypass_owner && bundle.permissions_to_use_backpack && !player_has_perm(viewer, &tier.permission_use) {
        let _ = state.storage.release_lock(backpack_uuid);
        return Err(bundle
            .messages
            .get("backpack-no-permission-use")
            .cloned()
            .unwrap_or_else(|| state.i18n.raw("errors.no_perm_use_tier")));
    }

    if !bypass_owner
        && tier.owner_only
        && !record.owner_uuid.is_empty()
        && !record.owner_uuid.eq_ignore_ascii_case(&viewer_str)
    {
        let _ = state.storage.release_lock(backpack_uuid);
        return Err(bundle
            .messages
            .get("not-owner")
            .cloned()
            .unwrap_or_else(|| state.i18n.raw("errors.not_owner")));
    }

    if !bypass_owner && bundle.backpack_cooldown_ms > 0 {
        state.cooldowns.lock().insert(viewer_std, Instant::now());
    }

    let parsed = BackpackStorage::parse_content(&record.content_json);
    let mut slots = vec![None; tier.size];
    for entry in parsed {
        let slot_idx = entry.slot;
        if slot_idx < slots.len() {
            slots[slot_idx] = Some(entry);
        }
    }

    let max_pages = tier.max_pages();
    let clamped_page = page.min(max_pages.saturating_sub(1));
    let session = OpenBackpackSession {
        backpack_uuid: backpack_uuid.to_owned(),
        tier_id: tier.id,
        page: clamped_page,
        max_pages,
        content_slots_per_page: tier.content_slots_per_page(),
        slots,
    };

    let container_id = match display_backpack_page(ctx, viewer, &bundle, &tier, &session) {
        Ok(id) => id,
        Err(e) => {
            let _ = state.storage.release_lock(backpack_uuid);
            return Err(state
                .i18n
                .get("errors.open_menu_failed", &[("error", &e.to_string())]));
        }
    };

    let rows = (tier.chest_page_size() / 9).clamp(1, 6);
    state.menus.open(
        viewer,
        container_id,
        "backpack",
        format!("minecraft:generic_9x{rows}"),
        (),
    );
    state.active_sessions.lock().insert(viewer_std, session);
    Ok(())
}

fn display_backpack_page(
    ctx: &Ctx<'_>,
    viewer: Uuid,
    _bundle: &LoadedBundle,
    tier: &BackpackTierConfig,
    session: &OpenBackpackSession,
) -> soulshale_plugin::Result<u32> {
    let rows = (tier.chest_page_size() / 9).clamp(1, 6) as u32;
    let raw_title = if tier.gui_title.trim().is_empty() {
        &tier.display_name
    } else {
        &tier.gui_title
    };
    let resolved_title = resolve_conditionals(
        raw_title,
        session.page + 1,
        session.max_pages,
        true,
    )
    .replace("%page%", &(session.page + 1).to_string())
    .replace("%max_pages%", &session.max_pages.to_string());

    let mut menu = Menu::chest(rows, to_text(&resolved_title));
    let offset = session.page * session.content_slots_per_page;

    for i in 0..session.content_slots_per_page {
        let idx = offset + i;
        if let Some(Some(entry)) = session.slots.get(idx)
            && let Ok(stack) = ItemStack::from_snbt(&entry.snbt)
            && !stack.is_empty()
        {
            menu = menu.set(i as u32, stack);
        }
    }

    if session.max_pages > 1 {
        for slot in 45..54 {
            let item = if slot == PREV_PAGE_SLOT && session.page > 0 {
                build_nav_item("minecraft:map", "<red><bold>←", 810_002)
            } else if slot == NEXT_PAGE_SLOT && session.page + 1 < session.max_pages {
                build_nav_item("minecraft:map", "<dark_green><bold>→", 810_003)
            } else {
                build_nav_item("minecraft:black_stained_glass_pane", " ", 810_001)
            };
            if let Some(stack) = item {
                menu = menu.set(slot as u32, stack);
            }
        }
    }

    ctx.player(viewer).open(&menu)
}

/// Captures the visible page from `open_menu` into the session snapshot.
fn capture_page_from_menu(session: &mut OpenBackpackSession, menu: &OpenMenu<'_>) {
    let offset = session.page * session.content_slots_per_page;
    for i in 0..session.content_slots_per_page {
        let idx = offset + i;
        if idx >= session.slots.len() {
            break;
        }
        let Ok(stack) = menu.slot(i as u32) else {
            continue;
        };
        if stack.is_empty() {
            session.slots[idx] = None;
        } else if let Ok(snbt) = stack.to_snbt() {
            let item_id = stack
                .kind()
                .ok()
                .and_then(|k| k.name().ok())
                .unwrap_or_default();
            let count = stack.count().unwrap_or(1);
            session.slots[idx] = Some(StoredSlot {
                slot: idx,
                snbt,
                item_id,
                count,
            });
        }
    }
}

/// Persists a player's active backpack session to SQLite and clears `is_open = 0`.
pub fn flush_and_close_session(
    state: &Arc<RuntimeState>,
    player_std: StdUuid,
    menu: Option<&OpenMenu<'_>>,
) {
    let Some(mut session) = state.active_sessions.lock().remove(&player_std) else {
        return;
    };
    if let Some(open_menu) = menu {
        capture_page_from_menu(&mut session, open_menu);
    }
    let stored: Vec<StoredSlot> = session.slots.into_iter().flatten().collect();
    let content_json = BackpackStorage::encode_content(&stored).unwrap_or_else(|_| "[]".to_owned());
    let player_str = player_std.hyphenated().to_string();
    let _ = state
        .storage
        .save_and_unlock(&session.backpack_uuid, &player_str, &content_json, true);
}

/// Flushes all open backpack sessions and releases all DB locks (used on disable/shutdown).
pub fn flush_all_sessions(state: &Arc<RuntimeState>) {
    let drained: Vec<(StdUuid, OpenBackpackSession)> =
        state.active_sessions.lock().drain().collect();
    for (player_std, session) in drained {
        let stored: Vec<StoredSlot> = session.slots.into_iter().flatten().collect();
        let content_json =
            BackpackStorage::encode_content(&stored).unwrap_or_else(|_| "[]".to_owned());
        let player_str = player_std.hyphenated().to_string();
        let _ = state
            .storage
            .save_and_unlock(&session.backpack_uuid, &player_str, &content_json, true);
    }
    let _ = state.storage.clear_all_locks();
    state.menus.clear();
}

/// Registers Soulshale gameplay/inventory events for backpacks.
pub fn register_events(load: &mut Load<Backpacks, Concurrent>) -> soulshale_plugin::Result<()> {
    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
        let uuid = to_std_uuid(ev.player());
        let _ = plugin.state.storage.upsert_player(uuid, ev.name());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, ctx, ev| {
        let uuid = to_std_uuid(ev.player());
        let menu = ctx.player(ev.player()).menu();
        flush_and_close_session(&plugin.state, uuid, Some(&menu));
        plugin.state.menus.close(ev.player());
        plugin.state.cooldowns.lock().remove(&uuid);
        Ok(())
    })?;

    load.on::<event::PlayerDropItem>().handle(|plugin, _ctx, ev| {
        let uuid = to_std_uuid(ev.player());
        if plugin.state.active_sessions.lock().contains_key(&uuid) {
            ev.cancel();
        }
        Ok(())
    })?;

    load.on::<event::PlayerInteract>().handle(|plugin, _ctx, ev| {
        let action = ev.action();
        if action != soulshale_plugin::abi::events::interact::USE_ITEM
            && action != soulshale_plugin::abi::events::interact::USE_ON_BLOCK
        {
            return Ok(());
        }
        let item_ref = ev.item();
        let Ok(stack) = item_ref.to_owned() else {
            return Ok(());
        };
        let Some(tag) = read_backpack_tag(&stack) else {
            return Ok(());
        };
        let viewer = ev.player();
        if !player_has_perm(viewer, "backpackplus.use") {
            return Ok(());
        }
        ev.cancel();
        let st = Arc::clone(&plugin.state);
        let bp_uuid = tag.backpack_uuid;
        abi_support::menu::defer_on_player(viewer, move |pctx| {
            if let Err(msg) = open_backpack(&st, pctx, viewer, &bp_uuid, false, 0) {
                let _ = Player::new(viewer).send(to_text(&msg));
            }
            Ok(())
        });
        Ok(())
    })?;

    load.on::<event::InventoryClick>().handle(|plugin, ctx, ev| {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = ev.player();
        if !plugin.state.menus.matches_menu_type(viewer, ev.menu_type()) {
            return Ok(());
        }
        let viewer_std = to_std_uuid(viewer);
        let slot = ev.slot();
        if slot < 0 {
            return Ok(());
        }
        let slot_u = slot as usize;

        // Check navigation bar clicks on paginated backpacks.
        let nav_action = {
            let sessions = plugin.state.active_sessions.lock();
            sessions.get(&viewer_std).and_then(|s| {
                if s.max_pages <= 1 || !(45..54).contains(&slot_u) {
                    None
                } else if slot_u == PREV_PAGE_SLOT && s.page > 0 {
                    Some(s.page - 1)
                } else if slot_u == NEXT_PAGE_SLOT && s.page + 1 < s.max_pages {
                    Some(s.page + 1)
                } else {
                    Some(s.page)
                }
            })
        };

        if let Some(target_page) = nav_action {
            ev.cancel();
            let maybe_switch = {
                let mut sessions = plugin.state.active_sessions.lock();
                if let Some(session) = sessions.get_mut(&viewer_std)
                    && target_page != session.page
                {
                    let menu = ctx.player(viewer).menu();
                    capture_page_from_menu(session, &menu);
                    session.page = target_page;
                    Some(session.clone())
                } else {
                    None
                }
            };
            if let Some(updated) = maybe_switch {
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(viewer, move |pctx| {
                    let bundle = st.bundle();
                    if let Some(tier) = bundle.tier(updated.tier_id)
                        && let Ok(container_id) =
                            display_backpack_page(pctx, viewer, &bundle, tier, &updated)
                    {
                        let rows = (tier.chest_page_size() / 9).clamp(1, 6);
                        st.menus.open(
                            viewer,
                            container_id,
                            "backpack",
                            format!("minecraft:generic_9x{rows}"),
                            (),
                        );
                    }
                    Ok(())
                });
            }
            return Ok(());
        }

        // Prevent nesting backpacks or inserting blacklisted/disallowed items.
        let (tier_id, top_content_size, active_bp_uuid) = {
            let sessions = plugin.state.active_sessions.lock();
            let Some(s) = sessions.get(&viewer_std) else {
                return Ok(());
            };
            (s.tier_id, s.content_slots_per_page, s.backpack_uuid.clone())
        };
        let bundle = plugin.state.bundle();
        let Some(tier) = bundle.tier(tier_id) else {
            return Ok(());
        };

        let in_top = slot_u < top_content_size;
        let is_quick_move = ev.click() == soulshale_plugin::abi::events::click::QUICK_MOVE;
        let is_swap = ev.click() == soulshale_plugin::abi::events::click::SWAP;

        // Block moving/swapping the currently open backpack item itself.
        if let Ok(clicked_stack) = ev.item().to_owned()
            && !clicked_stack.is_empty()
            && let Some(tag) = read_backpack_tag(&clicked_stack)
            && tag.backpack_uuid == active_bp_uuid
        {
            ev.cancel();
            return Ok(());
        }

        let reject_if_invalid = |stack: &ItemStack, ev: &mut soulshale_plugin::event::ClickEvent<'_>| -> bool {
            if let Err(msg_key) = validate_item_for_backpack(&bundle, tier, stack) {
                ev.cancel();
                let fallback = plugin.state.i18n.raw("errors.item_blocked");
                let msg = bundle.msg(msg_key, &fallback);
                let _ = Player::new(viewer).send(to_text(msg));
                return true;
            }
            false
        };

        if in_top
            && let Ok(cursor_stack) = ev.cursor().to_owned()
            && !cursor_stack.is_empty()
            && reject_if_invalid(&cursor_stack, ev)
        {
            return Ok(());
        }
        if !in_top
            && is_quick_move
            && let Ok(moved_stack) = ev.item().to_owned()
            && !moved_stack.is_empty()
            && reject_if_invalid(&moved_stack, ev)
        {
            return Ok(());
        }
        if in_top && is_swap {
            let src_slot = if ev.button() == 40 {
                Some("weapon.offhand".to_owned())
            } else if (0..=8).contains(&ev.button()) {
                Some(format!("hotbar.{}", ev.button()))
            } else {
                None
            };
            if let Some(sname) = src_slot
                && let Ok(swapped) = ctx.entity(viewer).slot(&sname)
                && !swapped.is_empty()
            {
                if let Some(tag) = read_backpack_tag(&swapped)
                    && tag.backpack_uuid == active_bp_uuid
                {
                    ev.cancel();
                    return Ok(());
                }
                let _ = reject_if_invalid(&swapped, ev);
            }
        }

        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, ev| {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = ev.player();
        if !plugin.state.menus.matches_menu_type(viewer, ev.menu_type()) {
            return Ok(());
        }
        let viewer_std = to_std_uuid(viewer);
        let Some((tier_id, top_size)) = plugin
            .state
            .active_sessions
            .lock()
            .get(&viewer_std)
            .map(|s| (s.tier_id, s.content_slots_per_page))
        else {
            return Ok(());
        };
        if ev.slots().iter().any(|&s| s >= 0 && (s as usize) < top_size) {
            let bundle = plugin.state.bundle();
            if let Some(tier) = bundle.tier(tier_id)
                && let Ok(cursor_stack) = ev.cursor().to_owned()
                && !cursor_stack.is_empty()
                && validate_item_for_backpack(&bundle, tier, &cursor_stack).is_err()
            {
                ev.cancel();
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, ev| {
            if ev.flags() & menu_flag::PLUGIN == 0 {
                return Ok(());
            }
            let viewer = ev.player();
            if plugin
                .state
                .menus
                .close_if_container(viewer, ev.container())
                .is_none()
            {
                return Ok(());
            }
            let viewer_std = to_std_uuid(viewer);
            let menu = ctx.player(viewer).menu();
            flush_and_close_session(&plugin.state, viewer_std, Some(&menu));
            Ok(())
        })?;

    load.on::<event::PlayerDeath>().handle(|plugin, ctx, ev| {
        let viewer = ev.player();
        let viewer_std = to_std_uuid(viewer);
        let menu = ctx.player(viewer).menu();
        flush_and_close_session(&plugin.state, viewer_std, Some(&menu));
        let bundle = plugin.state.bundle();
        if bundle.keep_backpacks_after_death {
            let perm = bundle.keep_backpacks_after_death_permission.trim();
            if perm.is_empty() || player_has_perm(viewer, perm) {
                let viewer_str = viewer_std.hyphenated().to_string();
                let owned = plugin
                    .state
                    .storage
                    .list_by_owner(&viewer_str)
                    .unwrap_or_default();
                let snapshot: Vec<String> = owned.into_iter().map(|b| b.backpack_uuid).collect();
                if let Ok(json) = serde_json::to_string(&snapshot) {
                    let _ = plugin.state.storage.save_death_items(&viewer_str, &json);
                }
            }
        }
        Ok(())
    })?;

    Ok(())
}
