//! Snapshot capture and restore helpers using Soulshale's `inventories` and `entities` ABI.

use soulshale_plugin::abi::entities::prop;
use soulshale_plugin::abi::inventories::{Holder, holder};
use soulshale_plugin::abi::{BlockPos, Location, Vec3, WorldHandle, item_stack};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ItemStack, Player, World, raw};

use crate::config::AxConfig;
use crate::model::{BackupSnapshot, NewBackup, SavedItem};
use crate::storage::{BackupStorage, now_epoch_secs};

/// Player main inventory + hotbar slot count.
pub const MAIN_SLOTS: usize = 36;
/// Player armor slot count (36..=39: feet, legs, chest, head).
pub const ARMOR_SLOTS: usize = 4;
/// Player offhand slot index.
pub const OFFHAND_SLOT: usize = 40;
/// Total slots read from `holder::ENTITY` for a player.
pub const PLAYER_INV_SLOTS: usize = 41;
/// Ender chest slot count.
pub const ENDER_SLOTS: usize = 27;

/// Converts a Soulshale ABI `Uuid` into a hyphenated lowercase string.
pub fn format_abi_uuid(id: soulshale_plugin::abi::Uuid) -> String {
    let bytes = abi_support::ffi::uuid_to_bytes(id);
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

/// Parses a hyphenated UUID string into a Soulshale ABI `Uuid`.
pub fn parse_abi_uuid(raw: &str) -> Option<soulshale_plugin::abi::Uuid> {
    let parsed = uuid::Uuid::parse_str(raw).ok()?;
    Some(abi_support::ffi::uuid_from_bytes(*parsed.as_bytes()))
}

/// Resolves a world's folder or dimension name from its handle.
pub fn world_name_of(world: WorldHandle) -> String {
    let mut out = String::new();
    let _ = World(world).info(|info| {
        // SAFETY: host lends `info.folder` for the duration of this closure.
        let folder = unsafe { abi_support::ffi::read_str(info.folder) }.unwrap_or("");
        // SAFETY: host lends `info.dimension` for the duration of this closure.
        let dim = unsafe { abi_support::ffi::read_str(info.dimension) }.unwrap_or("");
        let chosen = if !folder.is_empty() { folder } else { dim };
        if !chosen.is_empty() {
            out = chosen.to_owned();
        }
    });
    if out.is_empty() {
        "world".to_owned()
    } else {
        out
    }
}

/// Finds a loaded [`WorldHandle`] matching a world folder or dimension name.
pub fn find_world_by_name(target: &str) -> Option<WorldHandle> {
    if let Ok(found) = World::find(target) {
        return Some(found.0);
    }
    let worlds = World::all().ok()?;
    for world in worlds {
        let name = world_name_of(world.0);
        if name.eq_ignore_ascii_case(target) {
            return Some(world.0);
        }
    }
    None
}

fn entity_holder(player: soulshale_plugin::abi::Uuid) -> Holder {
    Holder {
        size: soulshale_plugin::abi::size_of::<Holder>(),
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

fn encode_stack(slot: u32, handle: soulshale_plugin::abi::ItemStack) -> Option<SavedItem> {
    let stack = ItemStack::from_handle(handle);
    if stack.is_empty() {
        return None;
    }
    let key = stack.kind().ok()?;
    let item_id = key.name().ok()?;
    let count = stack.count().ok().unwrap_or(0);
    if count == 0 {
        return None;
    }
    let snbt = stack.to_snbt().ok();
    Some(SavedItem {
        slot,
        item_id,
        count,
        snbt,
    })
}

/// Reconstructs an [`ItemStack`] from a [`SavedItem`], preferring SNBT when available.
pub fn decode_saved_item(item: &SavedItem) -> Option<ItemStack> {
    if let Some(ref snbt) = item.snbt
        && !snbt.is_empty()
        && let Ok(stack) = ItemStack::from_snbt(snbt)
    {
        return Some(stack);
    }
    ItemStack::of(&item.item_id, item.count.max(1)).ok()
}

/// Captures a live snapshot of an online player and persists it to SQLite WAL storage.
pub fn capture_and_store(
    ctx: &Ctx<'_>,
    storage: &BackupStorage,
    cfg: &AxConfig,
    player_id: soulshale_plugin::abi::Uuid,
    reason: &str,
) -> Option<i64> {
    let player = Player::new(player_id);
    let name = player.name().unwrap_or_else(|_| "unknown".to_owned());
    let uuid_str = format_abi_uuid(player_id);

    let (world, x, y, z) = ctx
        .player(player_id)
        .entity()
        .location()
        .ok()
        .map(|loc| (world_name_of(loc.world), loc.pos.x, loc.pos.y, loc.pos.z))
        .unwrap_or_else(|| ("world".to_owned(), 0.0, 64.0, 0.0));

    let ent = ctx.player(player_id).entity();
    let level = ent
        .get(prop::PLAYER_XP_LEVEL)
        .ok()
        .and_then(|v| match v {
            Value::Int(i) => i32::try_from(i).ok(),
            Value::Float(f) => Some(f as i32),
            _ => None,
        })
        .unwrap_or(0);
    let xp = ent
        .get(prop::PLAYER_XP_PROGRESS)
        .ok()
        .and_then(|v| match v {
            Value::Float(f) => Some(f),
            Value::Int(i) => Some(i as f64),
            _ => None,
        })
        .unwrap_or(0.0);

    let h = entity_holder(player_id);
    let mut handles = vec![item_stack::EMPTY; PLAYER_INV_SLOTS];
    let mut contents = Vec::new();
    let mut armor = Vec::new();
    let mut offhand = Vec::new();

    if raw::inventories::slots(ctx, &h, 0, &mut handles).is_ok() {
        for (idx, handle) in handles.into_iter().enumerate() {
            if handle == item_stack::EMPTY {
                continue;
            }
            if idx < MAIN_SLOTS {
                if let Some(item) = encode_stack(idx as u32, handle) {
                    contents.push(item);
                }
            } else if idx < MAIN_SLOTS + ARMOR_SLOTS {
                if let Some(item) = encode_stack((idx - MAIN_SLOTS) as u32, handle) {
                    armor.push(item);
                }
            } else if idx == OFFHAND_SLOT
                && let Some(item) = encode_stack(0, handle)
            {
                offhand.push(item);
            }
        }
    }

    let ender: Vec<SavedItem> = Vec::new();

    let created_at = now_epoch_secs();
    let input = NewBackup {
        player_uuid: &uuid_str,
        player_name: &name,
        reason,
        world: &world,
        x,
        y,
        z,
        level,
        xp,
        contents: &contents,
        armor: &armor,
        offhand: &offhand,
        ender: &ender,
        created_at,
    };

    let id = storage.insert_backup(&input).ok()?;

    // Enforce per-category and total save limits from config.yml.
    let parsed_reason = crate::config::BackupReason::parse(reason);
    if let Some(limit) = cfg.save_limit_for(&parsed_reason) {
        let _ = storage.enforce_player_limit(&uuid_str, Some(reason), limit);
    }
    if let Some(total_limit) = cfg.total_save_limit() {
        let _ = storage.enforce_player_limit(&uuid_str, None, total_limit);
    }

    Some(id)
}

/// Restores a snapshot onto an online player.
///
/// When `restore_xp` is `true`, experience level and progress are also restored.
pub fn restore_to_player(
    ctx: &Ctx<'_>,
    player_id: soulshale_plugin::abi::Uuid,
    snap: &BackupSnapshot,
    restore_xp: bool,
) -> bool {
    let mut stacks: Vec<Option<ItemStack>> = (0..PLAYER_INV_SLOTS).map(|_| None).collect();

    for item in &snap.contents {
        if let Some(idx) = usize::try_from(item.slot).ok().filter(|&i| i < MAIN_SLOTS) {
            stacks[idx] = decode_saved_item(item);
        }
    }
    for item in &snap.armor {
        if let Some(idx) = usize::try_from(item.slot).ok().filter(|&i| i < ARMOR_SLOTS) {
            stacks[MAIN_SLOTS + idx] = decode_saved_item(item);
        }
    }
    for item in &snap.offhand {
        if item.slot == 0 {
            stacks[OFFHAND_SLOT] = decode_saved_item(item);
        }
    }

    let handles: Vec<soulshale_plugin::abi::ItemStack> = stacks
        .iter()
        .map(|opt| opt.as_ref().map_or(item_stack::EMPTY, ItemStack::handle))
        .collect();

    let h = entity_holder(player_id);
    if raw::inventories::set_slots(ctx, &h, 0, &handles).is_err() {
        return false;
    }

    if restore_xp {
        let ent = ctx.player(player_id).entity();
        let _ = ent.set(prop::PLAYER_XP_LEVEL, &Value::Int(i64::from(snap.level)));
        let _ = ent.set(prop::PLAYER_XP_PROGRESS, &Value::Float(snap.xp));
    }

    let _ = ctx.player(player_id).resend_inventory();
    true
}

/// Gives a player shulker box item(s) containing the exported backup items in `minecraft:container`.
pub fn export_shulker_to_player(
    ctx: &Ctx<'_>,
    staff_id: soulshale_plugin::abi::Uuid,
    snap: &BackupSnapshot,
    chrono_fmt: &str,
) -> usize {
    let mut given = 0usize;
    let all_items: Vec<&SavedItem> = snap
        .contents
        .iter()
        .chain(snap.armor.iter())
        .chain(snap.offhand.iter())
        .collect();

    if all_items.is_empty() {
        return 0;
    }

    let player_mut = ctx.player(staff_id);
    let date_label = snap.format_time(chrono_fmt);

    for (chunk_idx, chunk) in all_items.chunks(ENDER_SLOTS).enumerate() {
        if let Ok(shulker) = ItemStack::of("minecraft:shulker_box", 1) {
            let mut container_entries = Vec::with_capacity(chunk.len());
            for (slot_idx, saved) in chunk.iter().enumerate() {
                if let Some(stack) = decode_saved_item(saved)
                    && let Ok(snbt) = stack.to_snbt()
                {
                    container_entries.push(format!("{{slot:{slot_idx},item:{snbt}}}"));
                }
            }
            let container_snbt = format!("[{}]", container_entries.join(","));
            if shulker
                .set_component("minecraft:container", &container_snbt)
                .is_err()
            {
                continue;
            }
            let name = format!(
                "Backup #{} ({}) [Part {}]",
                snap.id,
                snap.player_name,
                chunk_idx + 1
            );
            let lore = vec![
                Text::plain(format!("Player: {}", snap.player_name)),
                Text::plain(format!("Reason: {}", snap.reason)),
                Text::plain(format!("Date: {date_label}")),
                Text::plain(format!("Location: {}", snap.location_label())),
                Text::plain(format!("Items: {}", chunk.len())),
            ];
            let meta = ItemMeta::new().name(Text::plain(name)).lore(lore);
            let _ = shulker.apply(&meta);
            if player_mut.give(&shulker).is_ok() {
                given += 1;
            }
        }
    }
    given
}

/// Teleports `player_id` to the snapshot's saved world and coordinates.
pub fn teleport_to_snapshot(player_id: soulshale_plugin::abi::Uuid, snap: &BackupSnapshot) -> bool {
    let Some(world) = find_world_by_name(&snap.world) else {
        return false;
    };
    let loc = Location {
        world,
        pos: Vec3 {
            x: snap.x,
            y: snap.y,
            z: snap.z,
        },
        yaw: 0.0,
        pitch: 0.0,
    };
    Player::new(player_id).move_to(&loc).is_ok()
}
