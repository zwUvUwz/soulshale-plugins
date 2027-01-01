//! Live Soulshale runtime for `shulkerview`: opening 27-slot shulker GUIs from hand or
//! player inventory, strict anti-dupe guards, `minecraft:container` sync on close/quit/disable,
//! and config-driven protections (disabled worlds, commands, moving, placing, dispensing).

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::{click, interact, menu_flag};
use soulshale_plugin::abi::inventories::holder;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::abi::{data_type, game_mode, hand};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Menu, Player, Uuid, World, event, raw};
use uuid::Uuid as StdUuid;

use crate::config::LoadedBundle;
use crate::shulker::{
    AntiDupeGuard, ContainerSlotEntry, ItemInsertVerdict, SHULKER_SLOTS, ShulkerLock,
    ShulkerSourceSlot, decode_container_snbt, encode_container_snbt, is_shulker_box_id,
    validate_item_insert,
};
use crate::storage::ShulkerDb;
use crate::text::{extract_custom_name_plain, to_text};

/// Persistent data key used to stamp a unique lock UUID onto shulker items.
pub const SHULKER_UUID_PDC_KEY: &str = "axshulkers:uuid";

/// Minecraft menu type for a 27-slot shulker box GUI.
pub const SHULKER_MENU_TYPE: &str = "minecraft:generic_9x3";

/// Permission node to open shulker boxes.
pub const PERM_USE: &str = "shulkerview.use";
/// Permission node to modify contents inside opened shulker boxes.
pub const PERM_MODIFY: &str = "shulkerview.modify";
/// Permission node to bypass blacklisted worlds.
pub const PERM_BYPASS_WORLDS: &str = "shulkerview.bypass.worlds";
/// Permission node for admin subcommands.
pub const PERM_ADMIN: &str = "shulkerview.admin";
/// Permission node to reload configuration.
pub const PERM_RELOAD: &str = "shulkerview.reload";

/// Per-player open shulker session stored in [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct ShulkerMenuSession {
    /// Anti-dupe lock details for this session.
    pub lock: ShulkerLock,
}

/// Shared concurrent runtime state owned by [`crate::ShulkerView`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/shulkerview`).
    pub data_dir: PathBuf,
    /// Hot-reloadable AxShulkers YAML configuration bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Active open shulker box GUI sessions.
    pub sessions: OpenMenuTracker<ShulkerMenuSession>,
    /// Anti-dupe exclusive lock & cooldown tracker.
    pub guard: AntiDupeGuard,
    /// Optional SQLite WAL cache & audit log.
    pub db: Option<ShulkerDb>,
}

impl RuntimeState {
    /// Creates runtime state loading configs from `../AxShulkers/` (if present) or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let db = match ShulkerDb::open(&data_dir) {
            Ok(db) => Some(db),
            Err(e) => {
                soulshale_plugin::warn!("shulkerview failed to open shulkerview.db: {e}");
                None
            }
        };
        Self {
            data_dir,
            bundle: RwLock::new(bundle),
            sessions: OpenMenuTracker::new(),
            guard: AntiDupeGuard::new(),
            db,
        }
    }

    /// Cheap snapshot of the current config/messages bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml` and `messages.yml` from disk.
    pub fn reload(&self) -> Arc<LoadedBundle> {
        let cfg_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        *self.bundle.write() = Arc::clone(&fresh);
        fresh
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
        // SAFETY: host string is valid for the duration of the `info` callback.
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

/// Reads an item stack handle from a player's inventory slot (`0..=40`).
fn read_player_slot(ctx: &Ctx<'_>, player: Uuid, inv_slot: u32) -> Option<ItemStack> {
    let h = player_inv_holder(player);
    let mut handles = [soulshale_plugin::abi::item_stack::EMPTY; 1];
    raw::inventories::slots(ctx, &h, inv_slot, &mut handles).ok()?;
    let stack = ItemStack::from_handle(handles[0]);
    if stack.is_empty() {
        None
    } else {
        Some(stack)
    }
}

/// Writes an item stack back into a player's inventory slot (`0..=40`).
fn write_player_slot(ctx: &Ctx<'_>, player: Uuid, inv_slot: u32, stack: &ItemStack) -> bool {
    let h = player_inv_holder(player);
    raw::inventories::set_slots(ctx, &h, inv_slot, &[stack.handle()]).is_ok()
}

/// Extracts the normalized item ID (`minecraft:...`) from an [`ItemStack`].
fn item_id_of(stack: &ItemStack) -> Option<String> {
    if stack.is_empty() {
        return None;
    }
    stack.kind().ok()?.name().ok()
}

/// Extracts plain custom name (if any) from an [`ItemStack`].
fn custom_name_plain_of(stack: &ItemStack) -> Option<String> {
    let raw = stack.component("minecraft:custom_name").ok()?;
    extract_custom_name_plain(&raw)
}

/// Reads or assigns a persistent `axshulkers:uuid` PDC tag on a shulker item stack.
fn get_or_assign_shulker_uuid(stack: &ItemStack, write_if_missing: bool) -> StdUuid {
    if let Ok(Some((_, bytes))) = stack.data(SHULKER_UUID_PDC_KEY)
        && let Ok(s) = std::str::from_utf8(&bytes)
        && let Ok(parsed) = StdUuid::parse_str(s.trim())
    {
        return parsed;
    }
    let fresh = StdUuid::new_v4();
    if write_if_missing {
        let _ = stack.set_data(
            SHULKER_UUID_PDC_KEY,
            data_type::STRING,
            fresh.to_string().as_bytes(),
        );
    }
    fresh
}

/// Reads the player's currently held main-hand inventory slot index (`0..=8`).
fn main_hand_slot(ctx: &Ctx<'_>, player: Uuid) -> Option<u32> {
    let val = ctx.player(player).get(soulshale_plugin::prop::PLAYER_SELECTED_SLOT).ok()?;
    match val {
        soulshale_plugin::Value::Int(i) => u32::try_from(i).ok().filter(|&s| s < 9),
        _ => None,
    }
}

/// Maps a player-inventory slot inside a chest menu (`top = 27`) back to `ENTITY` index (`0..=35`).
#[must_use]
pub fn chest_menu_slot_to_player_inv(menu_slot: i32) -> Option<u32> {
    if (27..=53).contains(&menu_slot) {
        Some((menu_slot - 27 + 9) as u32)
    } else if (54..=62).contains(&menu_slot) {
        Some((menu_slot - 54) as u32)
    } else {
        None
    }
}

/// Opens the shulker box held in the player's main hand (or offhand).
pub fn open_held_shulker(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, player: Uuid) -> bool {
    if let Some(slot) = main_hand_slot(ctx, player)
        && let Some(stack) = read_player_slot(ctx, player, slot)
        && let Some(id) = item_id_of(&stack)
        && is_shulker_box_id(&id)
    {
        return open_shulker_at_slot(state, ctx, player, ShulkerSourceSlot { inv_slot: slot });
    }
    if let Some(stack) = read_player_slot(ctx, player, 40)
        && let Some(id) = item_id_of(&stack)
        && is_shulker_box_id(&id)
    {
        return open_shulker_at_slot(state, ctx, player, ShulkerSourceSlot { inv_slot: 40 });
    }
    let bundle = state.bundle();
    let _ = Player::new(player).send(to_text(&bundle.prefixed(&bundle.messages.errors.no_shulker)));
    false
}

/// Opens a shulker box stored at `source_slot` in `player`'s inventory.
pub fn open_shulker_at_slot(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    source_slot: ShulkerSourceSlot,
) -> bool {
    let bundle = state.bundle();
    if bundle.config.disable_shulker_opening {
        return false;
    }

    let p = Player::new(player);
    if !p.has_permission(PERM_USE).unwrap_or(false) {
        let _ = p.send(to_text(
            &bundle.prefixed(&bundle.messages.errors.no_permission),
        ));
        return false;
    }

    let info = p.info().ok();
    if let Some(ref info) = info
        && let Some(world_name) = world_folder_name(info.world)
        && bundle.config.is_world_blacklisted(&world_name)
        && !p.has_permission(PERM_BYPASS_WORLDS).unwrap_or(false)
    {
        let _ = p.send(to_text(
            &bundle.prefixed(&bundle.messages.errors.blacklisted_world),
        ));
        return false;
    }

    if let Some(rem) = state
        .guard
        .remaining_cooldown(player, bundle.config.open_cooldown_milliseconds)
    {
        let secs = rem.as_millis().div_ceil(1000).max(1);
        let msg = bundle
            .messages
            .cooldown
            .replace("%seconds%", &secs.to_string());
        let _ = p.send(to_text(&bundle.prefixed(&msg)));
        return false;
    }

    let Some(stack) = read_player_slot(ctx, player, source_slot.inv_slot) else {
        return false;
    };
    let Some(shulker_item_id) = item_id_of(&stack) else {
        return false;
    };
    if !is_shulker_box_id(&shulker_item_id) {
        return false;
    }

    // Prevent opening already-locked shulkers or opening a second one while one is active.
    let creative_mode = info.is_some_and(|i| i.game_mode == game_mode::CREATIVE);
    let can_modify = p.has_permission(PERM_MODIFY).unwrap_or(true);
    let shulker_uuid = get_or_assign_shulker_uuid(&stack, !creative_mode && can_modify);

    // Ensure the stack in inventory carries the assigned lock UUID before opening the GUI.
    if !creative_mode && can_modify {
        let _ = write_player_slot(ctx, player, source_slot.inv_slot, &stack);
    }

    let raw_container_snbt = stack.component("minecraft:container").unwrap_or_default();
    let effective_container_snbt = if bundle.config.enable_obfuscation {
        if let Some(ref db) = state.db {
            db.get_cache(shulker_uuid)
                .ok()
                .flatten()
                .map(|r| r.container_snbt)
                .unwrap_or_else(|| raw_container_snbt.clone())
        } else {
            raw_container_snbt.clone()
        }
    } else if raw_container_snbt.is_empty() {
        if let Some(ref db) = state.db {
            db.get_cache(shulker_uuid)
                .ok()
                .flatten()
                .map(|r| r.container_snbt)
                .unwrap_or_default()
        } else {
            String::new()
        }
    } else {
        raw_container_snbt.clone()
    };

    let lock = ShulkerLock {
        shulker_uuid,
        source_slot,
        shulker_item_id,
        can_modify,
        creative_mode,
        initial_container_snbt: effective_container_snbt.clone(),
    };

    if state.guard.try_acquire(player, lock.clone()).is_err() {
        return false;
    }

    let title_str = custom_name_plain_of(&stack)
        .unwrap_or_else(|| bundle.messages.shulker_title.clone());
    let mut built = Menu::chest(3, to_text(&title_str));

    let entries = decode_container_snbt(&effective_container_snbt);
    for entry in entries {
        if (entry.slot as usize) < SHULKER_SLOTS
            && let Ok(item) = ItemStack::from_snbt(&entry.item_snbt)
        {
            built = built.set(entry.slot as u32, item);
        }
    }

    let container_id = match ctx.player(player).open(&built) {
        Ok(id) => id,
        Err(e) => {
            state.guard.release_player(player);
            soulshale_plugin::warn!("shulkerview failed to open menu: {e}");
            return false;
        }
    };

    state.sessions.open(
        player,
        container_id,
        "shulkerview",
        SHULKER_MENU_TYPE,
        ShulkerMenuSession { lock },
    );
    state.guard.mark_opened(player);

    if let Some(ref db) = state.db {
        let editor = uuid_hex(player);
        let _ = db.log_audit(shulker_uuid, &editor, "open", 0);
    }

    if let Some(sound) = bundle.messages.open.sound_id() {
        let pos = p.position().map(|p| p.pos).unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
        let _ = p.sound(&sound, sound_source::BLOCK, pos, 0.5, 1.0);
    }
    if !bundle.messages.open.message.is_empty() {
        let _ = p.send(to_text(&bundle.prefixed(&bundle.messages.open.message)));
    }
    true
}

/// Syncs modified top-27 slots of the open shulker menu back into the locked item's
/// Vanilla 1.21 `minecraft:container` component and updates SQLite WAL cache.
pub fn sync_and_release_session(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    container_id: Option<u32>,
) {
    let session = match container_id {
        Some(cid) => state.sessions.close_if_container(player, cid),
        None => state.sessions.close(player),
    };
    let Some(session) = session else {
        return;
    };
    let lock = session.data.lock;
    state.guard.release_player(player);

    let bundle = state.bundle();
    let mut entries = Vec::new();
    let mut item_count = 0usize;

    if lock.can_modify {
        let menu = ctx.player(player).menu();
        for slot in 0..SHULKER_SLOTS as u32 {
            let Ok(stack) = menu.slot(slot) else {
                continue;
            };
            if stack.is_empty() {
                continue;
            }
            // Extra anti-dupe defense: never persist nested shulkers even if moved in weirdly.
            if let Some(id) = item_id_of(&stack)
                && is_shulker_box_id(&id)
            {
                let _ = ctx.player(player).give(&stack);
                continue;
            }
            if let Ok(snbt) = stack.to_snbt() {
                entries.push(ContainerSlotEntry {
                    slot: slot as u8,
                    item_snbt: snbt,
                });
                item_count += 1;
            }
        }

        let encoded = encode_container_snbt(&entries);
        let mut cache_ok = true;
        if let Some(ref db) = state.db {
            let editor = uuid_hex(player);
            if let Err(e) = db.upsert_cache(lock.shulker_uuid, &encoded, &editor) {
                cache_ok = false;
                soulshale_plugin::warn!(
                    "shulkerview: DB upsert_cache failed for {}; refusing to obfuscate container: {e}",
                    lock.shulker_uuid
                );
            }
            let _ = db.log_audit(lock.shulker_uuid, &editor, "close_save", item_count);
        }

        if let Some(target_stack) = read_player_slot(ctx, player, lock.source_slot.inv_slot)
            && let Some(target_id) = item_id_of(&target_stack)
            && is_shulker_box_id(&target_id)
            && target_stack
                .data(SHULKER_UUID_PDC_KEY)
                .ok()
                .flatten()
                .and_then(|(_, bytes)| std::str::from_utf8(&bytes).ok().map(str::to_owned))
                .and_then(|s| StdUuid::parse_str(s.trim()).ok())
                .is_some_and(|uid| uid == lock.shulker_uuid)
        {
            if bundle.config.enable_obfuscation && state.db.is_some() && cache_ok {
                let _ = target_stack.set_component("minecraft:container", "");
            } else {
                let _ = target_stack.set_component("minecraft:container", &encoded);
            }
            if bundle.config.auto_clear_shulkers
                || (bundle.config.auto_clear_in_creative && lock.creative_mode)
            {
                let _ = target_stack.remove_data(SHULKER_UUID_PDC_KEY);
            }
            let _ = write_player_slot(ctx, player, lock.source_slot.inv_slot, &target_stack);
        } else {
            soulshale_plugin::warn!(
                "shulkerview: target slot {} no longer matches shulker UUID {}; skipping item overwrite to prevent corruption",
                lock.source_slot.inv_slot,
                lock.shulker_uuid
            );
        }
    }

    let p = Player::new(player);
    if let Some(sound) = bundle.messages.close.sound_id() {
        let pos = p.position().map(|p| p.pos).unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
        let _ = p.sound(&sound, sound_source::BLOCK, pos, 0.5, 1.0);
    }
    if !bundle.messages.close.message.is_empty() {
        let _ = p.send(to_text(&bundle.prefixed(&bundle.messages.close.message)));
    }
}

/// Clears the `axshulkers:uuid` lock tag and DB cache entry for the shulker in the player's hand.
pub fn clear_held_shulker(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, player: Uuid) -> bool {
    let Some(slot) = main_hand_slot(ctx, player) else {
        return false;
    };
    let Some(stack) = read_player_slot(ctx, player, slot) else {
        return false;
    };
    let Some(id) = item_id_of(&stack) else {
        return false;
    };
    if !is_shulker_box_id(&id) {
        return false;
    }
    if let Ok(Some((_, bytes))) = stack.data(SHULKER_UUID_PDC_KEY)
        && let Ok(s) = std::str::from_utf8(&bytes)
        && let Ok(uid) = StdUuid::parse_str(s.trim())
        && let Some(ref db) = state.db
    {
        let _ = db.remove_cache(uid);
        let _ = db.log_audit(uid, &uuid_hex(player), "clear", 0);
    }
    let _ = stack.remove_data(SHULKER_UUID_PDC_KEY);
    write_player_slot(ctx, player, slot, &stack)
}

fn uuid_hex(u: Uuid) -> String {
    format!("{:016x}{:016x}", u.hi, u.lo)
}

/// Subscribes to all gameplay & anti-dupe events required for `shulkerview`.
pub fn register_events(load: &mut Load<crate::ShulkerView, Concurrent>) -> Result<()> {
    // 1. Right-click in air with a shulker box opens it directly.
    load.on::<event::PlayerInteract>().handle(|plugin, ctx, e| {
        if e.action() != interact::USE_ITEM {
            return Ok(());
        }
        let player = e.player();
        if plugin.state.guard.has_player_lock(player) {
            return Ok(());
        }
        let item = e.item();
        let Ok(key) = item.kind() else {
            return Ok(());
        };
        let Ok(id) = key.name() else {
            return Ok(());
        };
        if !is_shulker_box_id(&id) {
            return Ok(());
        }
        let slot = if e.hand() == hand::OFF {
            ShulkerSourceSlot { inv_slot: 40 }
        } else {
            let Some(s) = main_hand_slot(ctx, player) else {
                return Ok(());
            };
            ShulkerSourceSlot { inv_slot: s }
        };
        e.cancel();
        let st = Arc::clone(&plugin.state);
        abi_support::menu::defer_on_player(player, move |pctx| {
            open_shulker_at_slot(&st, pctx, player, slot);
            Ok(())
        });
        Ok(())
    })?;

    // 2. Inventory clicks: handle both (a) opening from inventory and (b) strict anti-dupe inside view.
    load.on::<event::InventoryClick>().handle(|plugin, _ctx, e| {
        let player = e.player();

        // Case A: Player currently has a shulker box GUI open.
        if e.flags() & menu_flag::PLUGIN != 0
            && plugin
                .state
                .sessions
                .matches_menu_type(player, e.menu_type())
            && let Some(session) = plugin.state.sessions.get_cloned(player)
        {
            let lock = &session.data.lock;

            // Block any click targeting or swapping the locked shulker box slot itself.
            if lock.blocks_locked_slot_click(e.slot(), e.click(), e.button()) {
                e.cancel();
                return Ok(());
            }

            let bundle = plugin.state.bundle();
            let in_top = e.slot() >= 0 && (e.slot() as usize) < SHULKER_SLOTS;

            // Read-only viewers cannot alter any slot inside the top 27 slots.
            if !lock.can_modify && (in_top || e.click() == click::QUICK_MOVE) {
                e.cancel();
                return Ok(());
            }

            // Anti-nesting & blacklist check when placing cursor item into top 27 slots.
            if in_top {
                let cursor = e.cursor();
                if let Ok(key) = cursor.kind()
                    && let Ok(cursor_id) = key.name()
                {
                    let plain_name = cursor
                        .to_owned()
                        .ok()
                        .and_then(|owned| custom_name_plain_of(&owned));
                    let blacklisted = bundle
                        .config
                        .is_item_blacklisted(&cursor_id, plain_name.as_deref());
                    let verdict = validate_item_insert(
                        lock.can_modify,
                        &cursor_id,
                        blacklisted,
                    );
                    if verdict != ItemInsertVerdict::Allow {
                        e.cancel();
                        if verdict == ItemInsertVerdict::BlockedBlacklisted
                            || verdict == ItemInsertVerdict::BlockedNestedShulker
                        {
                            let _ = Player::new(player).send(to_text(
                                &bundle.prefixed(&bundle.messages.errors.banned_item),
                            ));
                        }
                        return Ok(());
                    }
                }
            }

            // Anti-nesting & blacklist check when swapping via hotbar (1-9) or offhand (F-key) into top 27 slots.
            if in_top && e.click() == click::SWAP {
                let inv_slot = if e.button() == 40 {
                    Some(40u32)
                } else if (0..=8).contains(&e.button()) {
                    Some(e.button() as u32)
                } else {
                    None
                };
                if let Some(src_slot) = inv_slot
                    && let Some(swapped) = read_player_slot(_ctx, player, src_slot)
                    && let Some(swap_id) = item_id_of(&swapped)
                {
                    let plain_name = custom_name_plain_of(&swapped);
                    let blacklisted = bundle
                        .config
                        .is_item_blacklisted(&swap_id, plain_name.as_deref());
                    let verdict = validate_item_insert(lock.can_modify, &swap_id, blacklisted);
                    if verdict != ItemInsertVerdict::Allow {
                        e.cancel();
                        if verdict == ItemInsertVerdict::BlockedBlacklisted
                            || verdict == ItemInsertVerdict::BlockedNestedShulker
                        {
                            let _ = Player::new(player).send(to_text(
                                &bundle.prefixed(&bundle.messages.errors.banned_item),
                            ));
                        }
                        return Ok(());
                    }
                }
            }

            // Anti-nesting & blacklist check when shift-clicking from player inventory into shulker.
            if !in_top && e.click() == click::QUICK_MOVE {
                let item = e.item();
                if let Ok(key) = item.kind()
                    && let Ok(item_id) = key.name()
                {
                    let plain_name = item
                        .to_owned()
                        .ok()
                        .and_then(|owned| custom_name_plain_of(&owned));
                    let blacklisted = bundle
                        .config
                        .is_item_blacklisted(&item_id, plain_name.as_deref());
                    let verdict = validate_item_insert(
                        lock.can_modify,
                        &item_id,
                        blacklisted,
                    );
                    if verdict != ItemInsertVerdict::Allow {
                        e.cancel();
                        if verdict == ItemInsertVerdict::BlockedBlacklisted
                            || verdict == ItemInsertVerdict::BlockedNestedShulker
                        {
                            let _ = Player::new(player).send(to_text(
                                &bundle.prefixed(&bundle.messages.errors.banned_item),
                            ));
                        }
                        return Ok(());
                    }
                }
            }
            return Ok(());
        }

        // Case B: Right-click on a shulker box inside the player's own inventory opens it.
        let bundle = plugin.state.bundle();
        if !bundle.config.opening_from_inventory.enabled {
            return Ok(());
        }
        if e.click() != click::PICKUP || e.button() != 1 {
            return Ok(());
        }
        let menu_type = e.menu_type();
        let is_player_inv = menu_type == "minecraft:inventory" || menu_type == "minecraft:crafting";
        let is_ender =
            menu_type == "minecraft:generic_9x3" && bundle.config.opening_from_inventory.open_from_enderchest;
        if !is_player_inv && !is_ender {
            return Ok(());
        }
        let item = e.item();
        let Ok(key) = item.kind() else {
            return Ok(());
        };
        let Ok(item_id) = key.name() else {
            return Ok(());
        };
        if !is_shulker_box_id(&item_id) {
            return Ok(());
        }
        if is_player_inv {
            // In vanilla player inventory menu: 9..=35 main, 36..=44 hotbar, 45 offhand.
            let mapped = if (9..=35).contains(&e.slot()) {
                Some(e.slot() as u32)
            } else if (36..=44).contains(&e.slot()) {
                Some((e.slot() - 36) as u32)
            } else if e.slot() == 45 {
                Some(40)
            } else {
                None
            };
            if let Some(inv_slot) = mapped {
                e.cancel();
                let st = Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    open_shulker_at_slot(&st, pctx, player, ShulkerSourceSlot { inv_slot });
                    Ok(())
                });
            }
        }
        Ok(())
    })?;

    // 3. Block drags onto the locked shulker slot or forbidden items into the top 27 slots.
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        let Some(session) = plugin.state.sessions.get_cloned(player) else {
            return Ok(());
        };
        let lock = &session.data.lock;
        if lock.blocks_locked_slot_drag(e.slots()) {
            e.cancel();
            return Ok(());
        }
        let touches_top = e.slots().iter().any(|&s| s >= 0 && (s as usize) < SHULKER_SLOTS);
        if touches_top {
            if !lock.can_modify {
                e.cancel();
                return Ok(());
            }
            let cursor = e.cursor();
            if let Ok(key) = cursor.kind()
                && let Ok(cursor_id) = key.name()
            {
                let bundle = plugin.state.bundle();
                let plain_name = cursor
                    .to_owned()
                    .ok()
                    .and_then(|owned| custom_name_plain_of(&owned));
                let blacklisted = bundle
                    .config
                    .is_item_blacklisted(&cursor_id, plain_name.as_deref());
                if validate_item_insert(lock.can_modify, &cursor_id, blacklisted)
                    != ItemInsertVerdict::Allow
                {
                    e.cancel();
                }
            }
        }
        Ok(())
    })?;

    // 4. Sync modified contents back when the menu closes.
    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, e| {
            if e.flags() & menu_flag::PLUGIN == 0 {
                return Ok(());
            }
            sync_and_release_session(&plugin.state, ctx, e.player(), Some(e.container()));
            Ok(())
        })?;

    // 5. Block dropping items while viewing a shulker (prevents drop-while-open dupes).
    load.on::<event::PlayerDropItem>().handle(|plugin, _ctx, e| {
        if plugin.state.guard.has_player_lock(e.player()) {
            e.cancel();
        }
        Ok(())
    })?;

    // 6. Block swapping hands while viewing a shulker.
    load.on::<event::PlayerSwapHands>().handle(|plugin, _ctx, e| {
        if plugin.state.guard.has_player_lock(e.player()) {
            e.cancel();
        }
        Ok(())
    })?;

    // 7. Block running commands while a shulker is open (per config).
    load.on::<event::PlayerCommand>().handle(|plugin, _ctx, e| {
        let player = e.player();
        if !plugin.state.guard.has_player_lock(player) {
            return Ok(());
        }
        let bundle = plugin.state.bundle();
        if bundle.config.disable_commands_while_open {
            e.cancel();
            let _ = Player::new(player).send(to_text(
                &bundle.prefixed(&bundle.messages.errors.cant_run_commands),
            ));
        }
        Ok(())
    })?;

    // 8. Optionally close open shulker when player moves.
    load.on::<event::PlayerMove>().handle(|plugin, _ctx, e| {
        let player = e.player();
        if !plugin.state.guard.has_player_lock(player) {
            return Ok(());
        }
        let bundle = plugin.state.bundle();
        if !bundle.config.disable_moving_while_open {
            return Ok(());
        }
        let from = e.from();
        let to = e.to();
        if (from.pos.x - to.pos.x).abs() > 0.01
            || (from.pos.y - to.pos.y).abs() > 0.01
            || (from.pos.z - to.pos.z).abs() > 0.01
        {
            e.cancel();
            let _ = Player::new(player).send(to_text(
                &bundle.prefixed(&bundle.messages.errors.moving_disabled),
            ));
        }
        Ok(())
    })?;

    // 9. Optional block place guard.
    load.on::<event::BlockPlace>().handle(|plugin, _ctx, e| {
        if plugin.state.guard.has_player_lock(e.player()) {
            e.cancel();
            return Ok(());
        }
        let bundle = plugin.state.bundle();
        if !bundle.config.disable_shulker_placing {
            return Ok(());
        }
        if let Ok(key) = e.item().kind()
            && let Ok(id) = key.name()
            && is_shulker_box_id(&id)
        {
            e.cancel();
        }
        Ok(())
    })?;

    // 10. Optional dispenser guard.
    load.on::<event::BlockDispense>().handle(|plugin, _ctx, e| {
        let bundle = plugin.state.bundle();
        if !bundle.config.disable_shulker_dispensing {
            return Ok(());
        }
        if let Ok(key) = e.item().kind()
            && let Ok(id) = key.name()
            && is_shulker_box_id(&id)
        {
            e.cancel();
        }
        Ok(())
    })?;

    // 11. Flush & cleanup lock on player death (prevents post-death looting dupe).
    load.on::<event::PlayerDeath>().handle(|plugin, ctx, e| {
        sync_and_release_session(&plugin.state, ctx, e.player(), None);
        Ok(())
    })?;

    // 12. Cleanup lock & cooldown cache on disconnect.
    load.on::<event::PlayerLeave>().handle(|plugin, ctx, e| {
        sync_and_release_session(&plugin.state, ctx, e.player(), None);
        plugin.state.guard.remove_cooldown(e.player());
        Ok(())
    })?;

    Ok(())
}
