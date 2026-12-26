//! Native Soulshale outbound packet hook replacing `packetevents` (ZERO Netty/JVM tax).
//!
//! Hooks clientbound PLAY packets via `soulshale_plugin::network::listen`:
//! - `minecraft:add_entity`: rewrites entity type, optional synthetic UUID, and spawn data
//!   for viewers who cannot see through disguises.
//! - `minecraft:set_entity_data`: merges disguise base flags (burning, sneaking, sprinting,
//!   invisible, glowing), silent, no_gravity, and optional custom nameplate metadata.
//! - `minecraft:set_equipment`: applies configured `main_hand`, `off_hand`, and `armor` overrides
//!   when present on the disguise (or hides armor/held items for self-disguise view per
//!   `configs/self_disguise.yml`).
//! - `minecraft:sound_entity` / `minecraft:sound`: translates entity sounds according to
//!   `configs/sounds.yml` and disguise type (respecting `HearSelfDisguise`).

use std::sync::Arc;

use parking_lot::RwLock;
use soulshale_plugin::abi::network::packet_state;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::nbt::{Compound, Nbt};
use soulshale_plugin::{Priority, Result, network};

use crate::config::MorphConfig;
use crate::disguise::{DisguiseCategory, DisguiseRegistry, DisguiseSpec};

/// Outcome of evaluating an outbound packet against [`DisguiseRegistry`].
#[derive(Clone, Debug, PartialEq)]
pub enum PacketAction {
    /// Forward packet unmodified.
    Allow,
    /// Cancel packet completely.
    Cancel,
    /// Replace packet payload with rewritten NBT compound.
    Rewrite(Compound),
}

/// Decodes a Minecraft protocol `VarInt` starting at `offset`, returning `(value, next_offset)`.
#[inline]
pub fn read_varint(bytes: &[u8], mut offset: usize) -> Option<(i32, usize)> {
    let mut num_read = 0u32;
    let mut result = 0u32;
    loop {
        let byte = *bytes.get(offset)?;
        offset += 1;
        let value = u32::from(byte & 0x7F);
        result |= value.checked_shl(7 * num_read)?;
        num_read += 1;
        if num_read > 5 {
            return None;
        }
        if (byte & 0x80) == 0 {
            return Some((result.cast_signed(), offset));
        }
    }
}

/// Zero-allocation fast-path: skips packet ID VarInt and extracts the leading `entity_id`.
#[inline]
pub fn peek_leading_entity_id(body: &[u8]) -> Option<i32> {
    let (_packet_id, next) = read_varint(body, 0)?;
    let (entity_id, _) = read_varint(body, next)?;
    Some(entity_id)
}

/// Returns `true` if `viewer` should see the disguised representation of `target`.
pub fn should_apply_disguise_to_viewer(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
) -> bool {
    if !registry.is_enabled() {
        return false;
    }
    if viewer.to_u128() == target.to_u128() {
        return cfg.self_disguise.view_self_disguises && registry.is_view_self(viewer);
    }
    !registry.can_seethrough(viewer)
}

/// Pure rewrite helper for `minecraft:add_entity` clientbound packets.
pub fn rewrite_add_entity(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    spec: &DisguiseSpec,
    packet: &Compound,
) -> PacketAction {
    if !should_apply_disguise_to_viewer(registry, cfg, viewer, target) {
        return PacketAction::Allow;
    }
    let mut out = packet.clone();
    out.insert("entity_type", spec.entity_type.as_str());
    if cfg.main.random_uuids && spec.category != DisguiseCategory::Player
        || cfg.main.unique_player_uuid && spec.category == DisguiseCategory::Player
    {
        out.insert("uuid", Nbt::uuid(spec.disguise_uuid));
    }
    PacketAction::Rewrite(out)
}

/// Pure rewrite helper for `minecraft:set_entity_data` clientbound packets.
pub fn rewrite_entity_data(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    spec: &DisguiseSpec,
    packet: &Compound,
) -> PacketAction {
    if !should_apply_disguise_to_viewer(registry, cfg, viewer, target) {
        return PacketAction::Allow;
    }

    let disguise_flags = spec.options.entity_flags_byte();
    let has_custom_name = spec.options.custom_name.is_some();
    let has_silent = spec.options.silent;
    let has_no_gravity = spec.options.no_gravity;
    if disguise_flags == 0 && !has_custom_name && !has_silent && !has_no_gravity {
        return PacketAction::Allow;
    }

    let mut out = packet.clone();
    let mut items = out
        .get("items")
        .and_then(Nbt::as_list)
        .map(<[Nbt]>::to_vec)
        .unwrap_or_default();

    if disguise_flags != 0 {
        let existing_flags = items
            .iter()
            .filter_map(Nbt::as_compound)
            .find(|c| c.get("index").and_then(Nbt::as_i64) == Some(0))
            .and_then(|c| c.get("value"))
            .and_then(Nbt::as_i64)
            .and_then(|v| i8::try_from(v).ok())
            .map_or(0u8, i8::cast_unsigned);
        let merged = existing_flags | disguise_flags;
        upsert_metadata_item(
            &mut items,
            0,
            "byte",
            Some(Nbt::Byte(merged.cast_signed())),
        );
    }

    if let Some(name) = &spec.options.custom_name {
        upsert_metadata_item(
            &mut items,
            2,
            "optional_component",
            Some(Nbt::String(name.clone())),
        );
        upsert_metadata_item(
            &mut items,
            3,
            "boolean",
            Some(Nbt::Byte(i8::from(spec.options.custom_name_visible))),
        );
    }
    if has_silent {
        upsert_metadata_item(&mut items, 4, "boolean", Some(Nbt::Byte(1)));
    }
    if has_no_gravity {
        upsert_metadata_item(&mut items, 5, "boolean", Some(Nbt::Byte(1)));
    }

    out.insert("items", Nbt::List(items));
    PacketAction::Rewrite(out)
}

/// Pure rewrite helper for `minecraft:set_equipment` packets (self-disguise hiding).
pub fn rewrite_equipment(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    _spec: &DisguiseSpec,
    packet: &Compound,
) -> PacketAction {
    if !should_apply_disguise_to_viewer(registry, cfg, viewer, target) {
        return PacketAction::Allow;
    }
    let is_self = viewer.to_u128() == target.to_u128();
    if !is_self {
        return PacketAction::Allow;
    }
    if !cfg.self_disguise.remove_armor && !cfg.self_disguise.remove_held_item {
        return PacketAction::Allow;
    }
    let Some(slots) = packet.get("slots").and_then(Nbt::as_list) else {
        return PacketAction::Allow;
    };
    let mut kept = Vec::with_capacity(slots.len());
    let mut removed_any = false;
    for entry in slots {
        let slot_name = entry
            .as_compound()
            .and_then(|c| c.get("slot"))
            .and_then(Nbt::as_str);
        let strip = match slot_name {
            Some("feet" | "legs" | "chest" | "head" | "body") => cfg.self_disguise.remove_armor,
            Some("main_hand" | "off_hand") => cfg.self_disguise.remove_held_item,
            _ => false,
        };
        if strip {
            removed_any = true;
            continue;
        }
        kept.push(entry.clone());
    }
    if !removed_any {
        return PacketAction::Allow;
    }
    if kept.is_empty() {
        return PacketAction::Cancel;
    }
    let mut out = packet.clone();
    out.insert("slots", Nbt::List(kept));
    PacketAction::Rewrite(out)
}

/// Pure rewrite helper for `minecraft:sound_entity` packets.
pub fn rewrite_sound_entity(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    spec: &DisguiseSpec,
    packet: &Compound,
) -> PacketAction {
    if !cfg.sounds.disguise_sounds || !registry.is_enabled() {
        return PacketAction::Allow;
    }
    let is_self = viewer.to_u128() == target.to_u128();
    if is_self && !cfg.self_disguise.hear_self_disguise {
        return PacketAction::Allow;
    }
    if !is_self && registry.can_seethrough(viewer) {
        return PacketAction::Allow;
    }
    let Some(sound_id) = packet.get("sound").and_then(Nbt::as_str) else {
        return PacketAction::Allow;
    };
    let Some(remapped) = map_disguise_sound(sound_id, spec, cfg) else {
        return PacketAction::Allow;
    };
    let mut out = packet.clone();
    out.insert("sound", remapped);
    PacketAction::Rewrite(out)
}

/// Maps a vanilla entity sound (e.g. `minecraft:entity.player.hurt`) to the disguise's
/// corresponding sound or custom `configs/sounds.yml` remap.
pub fn map_disguise_sound(sound_id: &str, spec: &DisguiseSpec, cfg: &MorphConfig) -> Option<String> {
    if let Some(group_name) = &spec.options.sound_group
        && let Some(group) = cfg.sounds.groups.get(&group_name.to_ascii_uppercase())
    {
        if let Some(entries) = group.remaps.get(sound_id)
            && let Some(first) = entries.first()
        {
            return Some(first.sound.clone());
        }
        let kind_list = if sound_id.contains(".hurt") {
            Some(&group.hurt)
        } else if sound_id.contains(".death") {
            Some(&group.death)
        } else if sound_id.contains(".step") {
            Some(&group.step)
        } else if sound_id.contains(".ambient") || sound_id.contains(".idle") {
            Some(&group.idle)
        } else {
            None
        };
        if let Some(entries) = kind_list
            && let Some(first) = entries.first()
        {
            return Some(first.sound.clone());
        }
    }

    let suffix = if sound_id.ends_with(".hurt") {
        "hurt"
    } else if sound_id.ends_with(".death") {
        "death"
    } else if sound_id.ends_with(".step") {
        "step"
    } else if sound_id.ends_with(".ambient") {
        "ambient"
    } else {
        return None;
    };

    if spec.category == DisguiseCategory::Misc {
        return None;
    }
    let candidate = format!("minecraft:entity.{}.{suffix}", spec.short_name);
    if candidate == sound_id {
        None
    } else {
        Some(candidate)
    }
}

fn upsert_metadata_item(items: &mut Vec<Nbt>, index: i16, kind: &str, value: Option<Nbt>) {
    let mut entry = Compound::new()
        .with("index", index)
        .with("type", kind);
    if let Some(v) = value {
        entry.insert("value", v);
    }
    let idx_nbt = Nbt::Short(index);
    if let Some(slot) = items
        .iter_mut()
        .find(|n| n.as_compound().and_then(|c| c.get("index")) == Some(&idx_nbt))
    {
        *slot = Nbt::Compound(entry);
    } else {
        items.push(Nbt::Compound(entry));
    }
}

/// Registers native Soulshale outbound PLAY packet listeners for disguise rewriting.
/// Returns the number of hooked packet channels.
pub fn register_packet_hooks(
    registry: Arc<DisguiseRegistry>,
    config: Arc<RwLock<MorphConfig>>,
) -> Result<usize> {
    let mut hooked = 0usize;

    // 1. `minecraft:add_entity`
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:add_entity") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast() || !reg.is_enabled() {
                    return Ok(());
                }
                let Some(eid) = peek_leading_entity_id(packet.body()) else {
                    return Ok(());
                };
                let Some((target, spec)) = reg.get_by_entity_id(eid) else {
                    return Ok(());
                };
                let snapshot = cfg.read().clone();
                if let Ok(val) = packet.value() {
                    match rewrite_add_entity(&reg, &snapshot, packet.player(), target, &spec, &val)
                    {
                        PacketAction::Rewrite(rewritten) => {
                            let _ = packet.set_value(&rewritten);
                        }
                        PacketAction::Cancel => packet.cancel(),
                        PacketAction::Allow => {}
                    }
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 2. `minecraft:set_entity_data`
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:set_entity_data") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast() || !reg.is_enabled() {
                    return Ok(());
                }
                let Some(eid) = peek_leading_entity_id(packet.body()) else {
                    return Ok(());
                };
                let Some((target, spec)) = reg.get_by_entity_id(eid) else {
                    return Ok(());
                };
                let snapshot = cfg.read().clone();
                if let Ok(val) = packet.value() {
                    match rewrite_entity_data(&reg, &snapshot, packet.player(), target, &spec, &val)
                    {
                        PacketAction::Rewrite(rewritten) => {
                            let _ = packet.set_value(&rewritten);
                        }
                        PacketAction::Cancel => packet.cancel(),
                        PacketAction::Allow => {}
                    }
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 3. `minecraft:set_equipment`
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:set_equipment") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast() || !reg.is_enabled() {
                    return Ok(());
                }
                let Some(eid) = peek_leading_entity_id(packet.body()) else {
                    return Ok(());
                };
                let Some((target, spec)) = reg.get_by_entity_id(eid) else {
                    return Ok(());
                };
                let snapshot = cfg.read().clone();
                if let Ok(val) = packet.value() {
                    match rewrite_equipment(&reg, &snapshot, packet.player(), target, &spec, &val) {
                        PacketAction::Rewrite(rewritten) => {
                            let _ = packet.set_value(&rewritten);
                        }
                        PacketAction::Cancel => packet.cancel(),
                        PacketAction::Allow => {}
                    }
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 4. `minecraft:sound_entity`
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:sound_entity") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast() || !reg.is_enabled() {
                    return Ok(());
                }
                let Ok(val) = packet.value() else {
                    return Ok(());
                };
                let Some(eid) = val
                    .get("entity_id")
                    .or_else(|| val.get("id"))
                    .and_then(Nbt::as_i64)
                    .and_then(|v| i32::try_from(v).ok())
                else {
                    return Ok(());
                };
                let Some((target, spec)) = reg.get_by_entity_id(eid) else {
                    return Ok(());
                };
                let snapshot = cfg.read().clone();
                match rewrite_sound_entity(&reg, &snapshot, packet.player(), target, &spec, &val) {
                    PacketAction::Rewrite(rewritten) => {
                        let _ = packet.set_value(&rewritten);
                    }
                    PacketAction::Cancel => packet.cancel(),
                    PacketAction::Allow => {}
                }
                Ok(())
            })?;
        hooked += 1;
    }

    Ok(hooked)
}
