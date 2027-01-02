//! Native Soulshale outbound packet hook inspired by `packetevents` (ZERO Netty/JVM tax).
//!
//! Hooks clientbound PLAY packets via `soulshale_plugin::network::listen`:
//! - `minecraft:add_entity`: rewrites entity type, optional synthetic UUID, and spawn data
//!  for viewers who cannot see through disguises.
//! - `minecraft:set_entity_data`: merges disguise base flags (burning, sneaking, sprinting,
//!  invisible, glowing), silent, no_gravity, and optional custom nameplate metadata.
//! - `minecraft:set_equipment`: applies configured `main_hand`, `off_hand`, and `armor` overrides
//!  when present on the disguise (or hides armor/held items for self-disguise view per
//!  `configs/self_disguise.yml`).
//! - `minecraft:sound_entity` / `minecraft:sound`: translates entity sounds according to
//!  `configs/sounds.yml` and disguise type (respecting `HearSelfDisguise`).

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
    // Custom 3D ModelEngine rigs attach bone displays to the real host entity UUID/type.
    if spec.category == DisguiseCategory::Custom {
        return PacketAction::Allow;
    }
    let mut out = packet.clone();
    out.insert("entity_type", spec.entity_type.as_str());
    if spec.short_name == "falling_block"
        && let Some(state_id) = spec.options.block_state_id
    {
        out.insert("data", state_id);
    }
    if cfg.main.random_uuids && spec.category != DisguiseCategory::Player
        || cfg.main.unique_player_uuid && spec.category == DisguiseCategory::Player
    {
        out.insert("uuid", Nbt::uuid(spec.disguise_uuid));
    }
    PacketAction::Rewrite(out)
}

/// Writes a `VarInt` into `out`.
fn write_varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value.cast_unsigned();
    loop {
        if (v & !0x7F) == 0 {
            out.push(v as u8);
            return;
        }
        out.push(((v & 0x7F) as u8) | 0x80);
        v >>= 7;
    }
}

/// Reads a UTF-8 protocol string prefixed by its byte-length `VarInt`.
fn read_string(bytes: &[u8], offset: usize) -> Option<(&str, usize)> {
    let (len, start) = read_varint(bytes, offset)?;
    let len = usize::try_from(len).ok()?;
    let end = start.checked_add(len)?;
    let s = std::str::from_utf8(bytes.get(start..end)?).ok()?;
    Some((s, end))
}

/// Skips one network NBT tag payload (without root name) with bounded recursion depth.
fn skip_nbt_payload(bytes: &[u8], tag_type: u8, mut offset: usize, depth: u8) -> Option<usize> {
    if depth > 64 {
        return None;
    }
    match tag_type {
        0 => Some(offset),
        1 => offset.checked_add(1),
        2 => offset.checked_add(2),
        3 | 5 => offset.checked_add(4),
        4 | 6 => offset.checked_add(8),
        7 => {
            let len = i32::from_be_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?);
            offset.checked_add(4)?.checked_add(usize::try_from(len).ok()?)
        }
        8 => {
            let len = u16::from_be_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?);
            offset.checked_add(2)?.checked_add(usize::from(len))
        }
        9 => {
            let elem_type = *bytes.get(offset)?;
            offset = offset.checked_add(1)?;
            let len = i32::from_be_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?);
            offset = offset.checked_add(4)?;
            let count = usize::try_from(len).ok()?;
            for _ in 0..count {
                offset = skip_nbt_payload(bytes, elem_type, offset, depth + 1)?;
            }
            Some(offset)
        }
        10 => {
            loop {
                let child_type = *bytes.get(offset)?;
                offset = offset.checked_add(1)?;
                if child_type == 0 {
                    return Some(offset);
                }
                let name_len =
                    u16::from_be_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?);
                offset = offset.checked_add(2)?.checked_add(usize::from(name_len))?;
                offset = skip_nbt_payload(bytes, child_type, offset, depth + 1)?;
            }
        }
        11 => {
            let len = i32::from_be_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?);
            offset
                .checked_add(4)?
                .checked_add(usize::try_from(len).ok()?.checked_mul(4)?)
        }
        12 => {
            let len = i32::from_be_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?);
            offset
                .checked_add(4)?
                .checked_add(usize::try_from(len).ok()?.checked_mul(8)?)
        }
        _ => None,
    }
}

/// Skips one anonymous network NBT component (MC 1.20.2+: 1-byte type tag + payload).
fn skip_network_nbt(bytes: &[u8], offset: usize) -> Option<usize> {
    let tag_type = *bytes.get(offset)?;
    skip_nbt_payload(bytes, tag_type, offset.checked_add(1)?, 0)
}

/// Returns `true` if `viewer` should have `target`'s overhead nametag hidden.
#[must_use]
pub fn should_hide_nametag_for_viewer(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    spec: &DisguiseSpec,
) -> bool {
    if !registry.is_enabled() {
        return false;
    }
    let hide = spec
        .options
        .hide_name
        .unwrap_or(cfg.runtime.name_tag.hide_when_disguised);
    if !hide {
        return false;
    }
    if viewer.to_u128() == target.to_u128() {
        return should_apply_disguise_to_viewer(registry, cfg, viewer, target);
    }
    if !cfg.runtime.name_tag.hide_for_seethrough && registry.can_seethrough(viewer) {
        return false;
    }
    true
}

/// Pure rewrite helper for `minecraft:set_passengers` clientbound packets.
/// Filters out configured nameplate passenger entity types (`text_display`, `armor_stand`, ...).
pub fn rewrite_set_passengers(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    target: Uuid,
    spec: &DisguiseSpec,
    packet: &Compound,
) -> PacketAction {
    if !cfg.runtime.name_tag.hide_passenger_name_tags
        || !should_hide_nametag_for_viewer(registry, cfg, viewer, target, spec)
    {
        return PacketAction::Allow;
    }
    let Some(passengers) = packet.get("passengers") else {
        return PacketAction::Allow;
    };
    let ids: Option<Vec<i32>> = match passengers {
        Nbt::List(list) => Some(
            list.iter()
                .filter_map(Nbt::as_i64)
                .filter_map(|v| i32::try_from(v).ok())
                .collect(),
        ),
        Nbt::IntArray(arr) => Some(arr.clone()),
        _ => None,
    };
    let Some(ids) = ids else {
        return PacketAction::Allow;
    };
    let mut kept = Vec::with_capacity(ids.len());
    let mut removed_any = false;
    for pid in ids {
        let is_nametag_type = registry
            .cached_entity_type(pid)
            .is_some_and(|et| cfg.runtime.name_tag.is_passenger_nametag_type(&et));
        if is_nametag_type {
            removed_any = true;
            continue;
        }
        kept.push(pid);
    }
    if !removed_any {
        return PacketAction::Allow;
    }
    let mut out = packet.clone();
    match passengers {
        Nbt::IntArray(_) => out.insert("passengers", Nbt::IntArray(kept)),
        _ => out.insert(
            "passengers",
            Nbt::List(kept.into_iter().map(Nbt::Int).collect()),
        ),
    }
    PacketAction::Rewrite(out)
}

/// Inspects raw `minecraft:set_player_team` wire body, updates team-member cache, and optionally
/// patches `nametag_visibility` VarInt to `hidden_visibility` when any member is disguised with
/// nametag hidden. Returns `Some(rewritten_body)` only when a byte change is actually made.
pub fn rewrite_set_player_team_body(
    registry: &DisguiseRegistry,
    cfg: &MorphConfig,
    viewer: Uuid,
    is_broadcast: bool,
    body: &[u8],
) -> Option<Vec<u8>> {
    let (_pkt_id, off0) = read_varint(body, 0)?;
    let (team_name, off1) = read_string(body, off0)?;
    let method = *body.get(off1)?;
    let mut cursor = off1.checked_add(1)?;

    match method {
        // 1: Remove
        1 => {
            registry.record_team_remove(team_name);
            return None;
        }
        // 3: Join, 4: Leave
        3 | 4 => {
            let (count, next) = read_varint(body, cursor)?;
            let count = usize::try_from(count).ok()?;
            cursor = next;
            let mut members = Vec::with_capacity(count.min(256));
            for _ in 0..count {
                let (m, nx) = read_string(body, cursor)?;
                members.push(m.to_owned());
                cursor = nx;
            }
            if method == 3 {
                registry.record_team_join(
                    team_name,
                    &members,
                    cfg.runtime.name_tag.team_cache_limit,
                );
            } else {
                registry.record_team_leave(team_name, &members);
            }
            return None;
        }
        // 0: Add, 2: Change
        0 | 2 => {}
        _ => return None,
    }

    // Skip display_name, prefix, suffix anonymous network NBT components.
    cursor = skip_network_nbt(body, cursor)?;
    cursor = skip_network_nbt(body, cursor)?;
    cursor = skip_network_nbt(body, cursor)?;

    let vis_start = cursor;
    let (current_vis, vis_end) = read_varint(body, vis_start)?;
    let (_, after_collision) = read_varint(body, vis_end)?;
    let has_color = *body.get(after_collision)?;
    let mut after_color = after_collision.checked_add(1)?;
    if has_color != 0 {
        let (_, nx) = read_varint(body, after_color)?;
        after_color = nx;
    }
    let after_options = after_color.checked_add(1)?;

    let mut inline_members: Option<Vec<String>> = None;
    if method == 0 {
        let (count, next) = read_varint(body, after_options)?;
        let count = usize::try_from(count).ok()?;
        let mut m_cursor = next;
        let mut members = Vec::with_capacity(count.min(256));
        for _ in 0..count {
            let (m, nx) = read_string(body, m_cursor)?;
            members.push(m.to_owned());
            m_cursor = nx;
        }
        registry.record_team_set(team_name, &members, cfg.runtime.name_tag.team_cache_limit);
        inline_members = Some(members);
    }

    if !cfg.runtime.name_tag.hide_vanilla_team_name_tag || !registry.is_enabled() {
        return None;
    }
    if is_broadcast && !cfg.runtime.name_tag.hide_for_seethrough {
        return None;
    }
    if !is_broadcast
        && !cfg.runtime.name_tag.hide_for_seethrough
        && registry.can_seethrough(viewer)
    {
        return None;
    }

    let hidden_vis = cfg.runtime.name_tag.team_name_tag_visibility_hidden;
    if current_vis == hidden_vis {
        return None;
    }
    if !registry.team_has_hidden_nametag_disguise(
        team_name,
        inline_members.as_deref(),
        cfg.runtime.name_tag.hide_when_disguised,
    ) {
        return None;
    }

    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(body.get(..vis_start)?);
    write_varint(&mut out, hidden_vis);
    out.extend_from_slice(body.get(vis_end..)?);
    Some(out)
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
    let suppress_name_visible = !has_custom_name
        && cfg.runtime.name_tag.suppress_unset_custom_name_visible
        && should_hide_nametag_for_viewer(registry, cfg, viewer, target, spec);
    let has_silent = spec.options.silent;
    let has_no_gravity = spec.options.no_gravity;
    let baby_flag = if spec.category == DisguiseCategory::Mob
        && cfg.runtime.metadata.supports_baby(&spec.short_name)
    {
        spec.options.baby
    } else {
        None
    };

    // Strip player-only metadata indices that collide with Mob or Misc slots
    // (limits loaded dynamically from `config.yml`).
    let max_inherited_index: Option<i64> = match spec.category {
        DisguiseCategory::Player | DisguiseCategory::Custom => None,
        DisguiseCategory::Mob => Some(cfg.runtime.metadata.max_inherited_mob_index),
        DisguiseCategory::Misc => Some(cfg.runtime.metadata.max_inherited_misc_index),
    };

    let raw_items = packet.get("items").and_then(Nbt::as_list);
    let needs_strip = max_inherited_index.is_some_and(|max_idx| {
        raw_items.is_some_and(|slice| {
            slice.iter().any(|n| {
                n.as_compound()
                    .and_then(|c| c.get("index"))
                    .and_then(Nbt::as_i64)
                    .is_some_and(|idx| idx > max_idx)
            })
        })
    });

    if disguise_flags == 0
        && !has_custom_name
        && !suppress_name_visible
        && !has_silent
        && !has_no_gravity
        && baby_flag.is_none()
        && !needs_strip
    {
        return PacketAction::Allow;
    }

    let mut out = packet.clone();
    let mut items: Vec<Nbt> = raw_items
        .map(|slice| {
            slice
                .iter()
                .filter(|n| {
                    let Some(max_idx) = max_inherited_index else {
                        return true;
                    };
                    n.as_compound()
                        .and_then(|c| c.get("index"))
                        .and_then(Nbt::as_i64)
                        .is_none_or(|idx| idx <= max_idx)
                })
                .cloned()
                .collect()
        })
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
    } else if suppress_name_visible {
        upsert_metadata_item(&mut items, 3, "boolean", Some(Nbt::Byte(0)));
    }
    if has_silent {
        upsert_metadata_item(&mut items, 4, "boolean", Some(Nbt::Byte(1)));
    }
    if has_no_gravity {
        upsert_metadata_item(&mut items, 5, "boolean", Some(Nbt::Byte(1)));
    }
    if let Some(baby) = baby_flag {
        upsert_metadata_item(
            &mut items,
            cfg.runtime.metadata.baby_metadata_index,
            "boolean",
            Some(Nbt::Byte(i8::from(baby))),
        );
    }

    out.insert("items", Nbt::List(items));
    PacketAction::Rewrite(out)
}

/// Pure rewrite helper for `minecraft:set_equipment` packets (self-disguise hiding + custom 3D models).
pub fn rewrite_equipment(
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
    let is_self = viewer.to_u128() == target.to_u128();
    let (strip_armor, strip_held) = if spec.category == DisguiseCategory::Custom {
        (
            cfg.runtime.custom_models.hide_armor_for_custom_models,
            cfg.runtime.custom_models.hide_held_for_custom_models,
        )
    } else if is_self {
        (
            cfg.self_disguise.remove_armor,
            cfg.self_disguise.remove_held_item,
        )
    } else {
        (false, false)
    };
    if !strip_armor && !strip_held {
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
            Some("feet" | "legs" | "chest" | "head" | "body") => strip_armor,
            Some("main_hand" | "off_hand") => strip_held,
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
    config: Arc<RwLock<Arc<MorphConfig>>>,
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
                let snapshot = Arc::clone(&cfg.read());
                let tracked_disguise = reg.get_by_entity_id(eid);
                // Cache potential nameplate passenger types even when the entity itself is not disguised.
                if snapshot.runtime.name_tag.hide_passenger_name_tags
                    && let Ok(val) = packet.value()
                {
                    if let Some(et) = val.get("entity_type").and_then(Nbt::as_str)
                        && snapshot.runtime.name_tag.is_passenger_nametag_type(et)
                    {
                        reg.record_entity_type(
                            eid,
                            et,
                            snapshot.runtime.name_tag.passenger_type_cache_limit,
                        );
                    }
                    if let Some((target, spec)) = tracked_disguise {
                        match rewrite_add_entity(
                            &reg,
                            &snapshot,
                            packet.player(),
                            target,
                            &spec,
                            &val,
                        ) {
                            PacketAction::Rewrite(rewritten) => {
                                if let Err(err) = packet.set_value(&rewritten) {
                                    soulshale_plugin::warn!(
                                        "morphdisguise: add_entity rewrite failed eid={eid} type={}: {err}",
                                        spec.entity_type
                                    );
                                }
                            }
                            PacketAction::Cancel => packet.cancel(),
                            PacketAction::Allow => {}
                        }
                    }
                    return Ok(());
                }
                let Some((target, spec)) = tracked_disguise else {
                    return Ok(());
                };
                match packet.value() {
                    Ok(val) => {
                        match rewrite_add_entity(
                            &reg,
                            &snapshot,
                            packet.player(),
                            target,
                            &spec,
                            &val,
                        ) {
                            PacketAction::Rewrite(rewritten) => {
                                if let Err(err) = packet.set_value(&rewritten) {
                                    soulshale_plugin::warn!(
                                        "morphdisguise: add_entity rewrite failed eid={eid} type={}: {err}",
                                        spec.entity_type
                                    );
                                }
                            }
                            PacketAction::Cancel => packet.cancel(),
                            PacketAction::Allow => {}
                        }
                    }
                    Err(err) => {
                        soulshale_plugin::warn!(
                            "morphdisguise: add_entity decode failed eid={eid}: {err}"
                        );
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
                let snapshot = Arc::clone(&cfg.read());
                if let Ok(val) = packet.value() {
                    match rewrite_entity_data(&reg, &snapshot, packet.player(), target, &spec, &val)
                    {
                        PacketAction::Rewrite(rewritten) => {
                            if let Err(err) = packet.set_value(&rewritten) {
                                soulshale_plugin::debug!("morphdisguise: set_entity_data rewrite failed: {err}");
                            }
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
                let snapshot = Arc::clone(&cfg.read());
                if let Ok(val) = packet.value() {
                    match rewrite_equipment(&reg, &snapshot, packet.player(), target, &spec, &val) {
                        PacketAction::Rewrite(rewritten) => {
                            if let Err(err) = packet.set_value(&rewritten) {
                                soulshale_plugin::debug!("morphdisguise: set_equipment rewrite failed: {err}");
                            }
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
                let snapshot = Arc::clone(&cfg.read());
                match rewrite_sound_entity(&reg, &snapshot, packet.player(), target, &spec, &val) {
                    PacketAction::Rewrite(rewritten) => {
                        if let Err(err) = packet.set_value(&rewritten) {
                            soulshale_plugin::debug!("morphdisguise: sound_entity rewrite failed: {err}");
                        }
                    }
                    PacketAction::Cancel => packet.cancel(),
                    PacketAction::Allow => {}
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 5. `minecraft:set_passengers` (strips configured nameplate passenger entities on disguised vehicles)
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:set_passengers") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast() || !reg.is_enabled() {
                    return Ok(());
                }
                let Some(vehicle_eid) = peek_leading_entity_id(packet.body()) else {
                    return Ok(());
                };
                let Some((target, spec)) = reg.get_by_entity_id(vehicle_eid) else {
                    return Ok(());
                };
                let snapshot = Arc::clone(&cfg.read());
                if !snapshot.runtime.name_tag.hide_passenger_name_tags {
                    return Ok(());
                }
                if let Ok(val) = packet.value() {
                    match rewrite_set_passengers(
                        &reg,
                        &snapshot,
                        packet.player(),
                        target,
                        &spec,
                        &val,
                    ) {
                        PacketAction::Rewrite(rewritten) => {
                            if let Err(err) = packet.set_value(&rewritten) {
                                soulshale_plugin::debug!(
                                    "morphdisguise: set_passengers rewrite failed: {err}"
                                );
                            }
                        }
                        PacketAction::Cancel => packet.cancel(),
                        PacketAction::Allow => {}
                    }
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 6. `minecraft:set_player_team` (tracks team members & forces configured nametag visibility)
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:set_player_team") {
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                let snapshot = Arc::clone(&cfg.read());
                if let Some(rewritten) = rewrite_set_player_team_body(
                    &reg,
                    &snapshot,
                    packet.player(),
                    packet.is_broadcast(),
                    packet.body(),
                ) && let Err(err) = packet.set_body(&rewritten)
                {
                    soulshale_plugin::debug!("morphdisguise: set_player_team rewrite failed: {err}");
                }
                Ok(())
            })?;
        hooked += 1;
    }

    Ok(hooked)
}
