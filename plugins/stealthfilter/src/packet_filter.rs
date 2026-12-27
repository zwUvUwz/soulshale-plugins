//! Native Soulshale packet interceptor (replaces ProtocolLib with ZERO Netty/JVM tax).
//!
//! Hooks clientbound PLAY packets directly on Soulshale's network threads via
//! `soulshale_plugin::network::listen`:
//! - **Entity packets** (`add_entity`, `move_entity_*`, `teleport_entity`, `entity_position_sync`,
//!   `rotate_head`, `set_entity_data`, `set_equipment`, `animate`, `set_entity_motion`,
//!   `entity_event`, `hurt_animation`, `take_item_entity`): zero-allocation VarInt fast-path
//!   checking `entity_id -> hidden_player`!
//! - **Sound packets** (`minecraft:sound`, `minecraft:sound_entity`): suppresses footsteps,
//!   chests, doors, eating, combat, and entity sounds emitted by hidden players within
//!   `sound-radius` (and `350ms` action window matching StealthGuard).
//! - **Particle packets** (`minecraft:level_particles`): suppresses particles emitted near hidden
//!   players within `particle-radius`.
//! - **Tablist packets** (`minecraft:player_info_update`): strips hidden player entries from
//!   `entries` (rewriting if partial, cancelling if all entries were hidden).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::network::packet_state;
use soulshale_plugin::abi::{Uuid, Vec3, WorldHandle};
use soulshale_plugin::nbt::{Compound, Nbt};
use soulshale_plugin::{Priority, Result, network};

use crate::config::{ProtocolStealthConfig, StealthConfig};
use crate::matrix::{StealthMatrix, UuidKey};

/// Proximity radius squared (1.5 blocks) for attributing local sounds/particles.
pub const PROXIMITY_RADIUS_SQ: f64 = 2.25;
/// Recent action window matching StealthGuard's `SpatialSoundParticleInterceptor` (350 ms).
pub const ACTION_WINDOW_MS: u64 = 350;

/// Per-player spatial snapshot maintained lock-free for network-thread packet attribution.
#[derive(Clone, Copy, Debug)]
pub struct PlayerSpatialState {
    /// World handle (`WorldHandle`).
    pub world: WorldHandle,
    /// Last known world coordinates.
    pub pos: Vec3,
    /// Last block/interact/swing/move action timestamp.
    pub last_action_at: Instant,
    /// Optional last interacted block center (chest/door/trapdoor/button).
    pub last_action_pos: Option<Vec3>,
}

/// Lock-free spatial registry read on network threads without touching worlds.
#[derive(Debug, Default)]
pub struct SpatialRegistry {
    states: DashMap<UuidKey, PlayerSpatialState>,
}

impl SpatialRegistry {
    /// Creates an empty spatial registry.
    pub fn new() -> Self {
        Self {
            states: DashMap::new(),
        }
    }

    /// Updates a player's world position.
    pub fn update_position(&self, player: Uuid, world: WorldHandle, pos: Vec3) {
        let key = UuidKey::from(player);
        let now = Instant::now();
        self.states
            .entry(key)
            .and_modify(|s| {
                s.world = world;
                s.pos = pos;
                s.last_action_at = now;
            })
            .or_insert(PlayerSpatialState {
                world,
                pos,
                last_action_at: now,
                last_action_pos: None,
            });
    }

    /// Records a world action (block break/place, container open, attack, item use) at `action_pos`.
    pub fn record_action(
        &self,
        player: Uuid,
        world: WorldHandle,
        player_pos: Vec3,
        action_pos: Option<Vec3>,
    ) {
        let key = UuidKey::from(player);
        let now = Instant::now();
        self.states.insert(
            key,
            PlayerSpatialState {
                world,
                pos: player_pos,
                last_action_at: now,
                last_action_pos: action_pos,
            },
        );
    }

    /// Removes a player when they disconnect.
    pub fn remove(&self, player: Uuid) {
        self.states.remove(&UuidKey::from(player));
    }

    /// Returns a copy of `player`'s spatial state, if tracked.
    pub fn get(&self, player: Uuid) -> Option<PlayerSpatialState> {
        self.states.get(&UuidKey::from(player)).map(|r| *r.value())
    }
}

/// Pure outcome of inspecting a clientbound packet for a specific viewer.
#[derive(Clone, Debug, PartialEq)]
pub enum FilterDecision {
    /// Let packet through unchanged.
    Allow,
    /// Drop packet completely for this viewer.
    Cancel,
    /// Rewrite packet value (used for partial `player_info_update` filtering).
    Rewrite(Compound),
}

/// Reads a Minecraft protocol `VarInt` starting at `offset`, returning `(value, next_offset)`.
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

/// Zero-allocation fast-path: skips the packet-ID `VarInt` and extracts the first field `VarInt`
/// (which is `entity_id` for `add_entity`, `move_entity_*`, `teleport_entity`, `rotate_head`,
/// `set_entity_data`, `set_equipment`, `animate`, `set_entity_motion`, `hurt_animation`,
/// `sound_entity`, etc.).
#[inline]
pub fn peek_leading_entity_id(body: &[u8]) -> Option<i32> {
    let (_packet_id, next) = read_varint(body, 0)?;
    let (entity_id, _) = read_varint(body, next)?;
    Some(entity_id)
}

/// Zero-allocation fast-path for `minecraft:take_item_entity`, whose fields are
/// `(item_entity_id: VarInt, collector_entity_id: VarInt, amount: VarInt)`.
#[inline]
pub fn peek_second_varint_entity_id(body: &[u8]) -> Option<i32> {
    let (_packet_id, next) = read_varint(body, 0)?;
    let (_first, next2) = read_varint(body, next)?;
    let (second, _) = read_varint(body, next2)?;
    Some(second)
}

/// Pure decision function for entity-scoped packets (entity updates, `sound_entity`, etc.).
pub fn decide_entity_packet(
    matrix: &StealthMatrix,
    viewer: Uuid,
    entity_id: i32,
    suppression_enabled: bool,
) -> FilterDecision {
    if !suppression_enabled || !matrix.is_enabled() || viewer.is_nil() {
        return FilterDecision::Allow;
    }
    let Some(target) = matrix.uuid_for_entity_id(entity_id) else {
        return FilterDecision::Allow;
    };
    if matrix.can_see_uuid(viewer, target) {
        FilterDecision::Allow
    } else {
        FilterDecision::Cancel
    }
}

/// Pure decision function for spatial packets (`minecraft:sound`, `minecraft:level_particles`).
///
/// Suppresses the packet for `viewer` if:
/// 1. At least one player hidden from `viewer` (in the same world) is within `max_radius` AND
///    either directly at the emission point (`<= PROXIMITY_RADIUS_SQ`) or performed a recent
///    action (within `ACTION_WINDOW_MS`) near the emission point.
/// 2. No *visible* player (including `viewer`) is strictly closer to the emission point than the
///    closest hidden player (prevents suppressing the viewer's own footsteps or a visible friend's
///    door sound).
pub fn decide_spatial_packet(
    matrix: &StealthMatrix,
    spatial: &SpatialRegistry,
    viewer: Uuid,
    origin: Vec3,
    max_radius: f64,
    suppression_enabled: bool,
    now: Instant,
) -> FilterDecision {
    if !suppression_enabled || !matrix.is_enabled() || viewer.is_nil() || max_radius <= 0.0 {
        return FilterDecision::Allow;
    }
    if matrix.is_bypassing(viewer) {
        return FilterDecision::Allow;
    }
    let Some(viewer_state) = spatial.get(viewer) else {
        return FilterDecision::Allow;
    };
    let max_r_sq = max_radius * max_radius;
    let action_window = Duration::from_millis(ACTION_WINDOW_MS);

    let mut closest_hidden_sq = f64::INFINITY;
    let mut closest_visible_sq = dist_sq(viewer_state.pos, origin);

    for entry in &spatial.states {
        let candidate = Uuid::from(*entry.key());
        if candidate.to_u128() == viewer.to_u128() {
            continue;
        }
        let st = *entry.value();
        if st.world.index != viewer_state.world.index
            || st.world.generation != viewer_state.world.generation
        {
            continue;
        }
        let mut d_sq = dist_sq(st.pos, origin);
        if let Some(act_pos) = st.last_action_pos
            && now.saturating_duration_since(st.last_action_at) <= action_window
        {
            d_sq = d_sq.min(dist_sq(act_pos, origin));
        }

        if matrix.can_see_uuid(viewer, candidate) {
            if d_sq < closest_visible_sq {
                closest_visible_sq = d_sq;
            }
        } else if d_sq <= max_r_sq {
            let recent_action = now.saturating_duration_since(st.last_action_at) <= action_window;
            if (d_sq <= PROXIMITY_RADIUS_SQ || recent_action) && d_sq < closest_hidden_sq {
                closest_hidden_sq = d_sq;
            }
        }
    }

    if closest_hidden_sq.is_finite() && closest_hidden_sq < closest_visible_sq {
        FilterDecision::Cancel
    } else {
        FilterDecision::Allow
    }
}

/// Pure decision function for `minecraft:player_info_update` tablist packets.
///
/// Strips entries whose player UUID is hidden from `viewer`.
pub fn decide_player_info_packet(
    matrix: &StealthMatrix,
    viewer: Uuid,
    packet: &Compound,
    tablist_suppression: bool,
) -> FilterDecision {
    if !tablist_suppression || !matrix.is_enabled() || viewer.is_nil() {
        return FilterDecision::Allow;
    }
    let Some(entries) = packet.get("entries").and_then(Nbt::as_list) else {
        return FilterDecision::Allow;
    };
    if entries.is_empty() {
        return FilterDecision::Allow;
    }

    let mut kept = Vec::with_capacity(entries.len());
    let mut removed_any = false;

    for entry in entries {
        let entry_uuid = entry
            .as_compound()
            .and_then(|c| c.get("id"))
            .and_then(Nbt::as_uuid);
        if let Some(target_uuid) = entry_uuid
            && !matrix.can_see_uuid(viewer, target_uuid)
        {
            removed_any = true;
            continue;
        }
        kept.push(entry.clone());
    }

    if !removed_any {
        return FilterDecision::Allow;
    }
    if kept.is_empty() {
        return FilterDecision::Cancel;
    }
    let mut rewritten = packet.clone();
    rewritten.insert("entries", Nbt::List(kept));
    FilterDecision::Rewrite(rewritten)
}

/// Extracts `(x, y, z)` coordinates from a decoded `minecraft:sound` or `minecraft:level_particles`
/// NBT compound.
pub fn extract_packet_coords(compound: &Compound, fixed_point_eighth: bool) -> Option<Vec3> {
    if let Some(pos) = compound.get("pos").and_then(Nbt::as_list)
        && pos.len() == 3
    {
        let x = pos[0].as_f64()?;
        let y = pos[1].as_f64()?;
        let z = pos[2].as_f64()?;
        return Some(Vec3 { x, y, z });
    }
    let x = compound.get("x").and_then(Nbt::as_f64)?;
    let y = compound.get("y").and_then(Nbt::as_f64)?;
    let z = compound.get("z").and_then(Nbt::as_f64)?;
    if fixed_point_eighth {
        // Legacy/Vanilla sound packet stores fixed-point int * 8 if integer-encoded.
        let is_int = matches!(compound.get("x"), Some(Nbt::Int(_)));
        if is_int {
            return Some(Vec3 {
                x: x / 8.0,
                y: y / 8.0,
                z: z / 8.0,
            });
        }
    }
    Some(Vec3 { x, y, z })
}

#[inline]
fn dist_sq(a: Vec3, b: Vec3) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let dz = a.z - b.z;
    dx * dx + dy * dy + dz * dz
}

/// Clientbound entity packets whose first field after packet ID is `entity_id: VarInt`.
const ENTITY_VARINT_PACKETS: &[&str] = &[
    "minecraft:add_entity",
    "minecraft:move_entity_pos",
    "minecraft:move_entity_pos_rot",
    "minecraft:move_entity_rot",
    "minecraft:teleport_entity",
    "minecraft:entity_position_sync",
    "minecraft:rotate_head",
    "minecraft:set_entity_data",
    "minecraft:set_equipment",
    "minecraft:animate",
    "minecraft:set_entity_motion",
    "minecraft:hurt_animation",
];

/// Lock-free mirror of [`ProtocolStealthConfig`] boolean toggles for zero-lock packet checks.
#[derive(Debug)]
pub struct ProtocolFlags {
    entity_suppression: AtomicBool,
    sound_suppression: AtomicBool,
    particle_suppression: AtomicBool,
    tablist_suppression: AtomicBool,
}

impl ProtocolFlags {
    /// Creates atomic flags initialized from `cfg`.
    pub fn from_config(cfg: ProtocolStealthConfig) -> Self {
        Self {
            entity_suppression: AtomicBool::new(cfg.entity_suppression),
            sound_suppression: AtomicBool::new(cfg.sound_suppression),
            particle_suppression: AtomicBool::new(cfg.particle_suppression),
            tablist_suppression: AtomicBool::new(cfg.tablist_suppression),
        }
    }

    /// Updates all toggle flags atomically after config reload.
    pub fn update(&self, cfg: ProtocolStealthConfig) {
        self.entity_suppression
            .store(cfg.entity_suppression, Ordering::Relaxed);
        self.sound_suppression
            .store(cfg.sound_suppression, Ordering::Relaxed);
        self.particle_suppression
            .store(cfg.particle_suppression, Ordering::Relaxed);
        self.tablist_suppression
            .store(cfg.tablist_suppression, Ordering::Relaxed);
    }
}

/// Registers all native Soulshale packet listeners on PLAY clientbound traffic.
/// Returns the number of successfully hooked packet channels.
pub fn register_packet_listeners(
    matrix: Arc<StealthMatrix>,
    spatial: Arc<SpatialRegistry>,
    config: Arc<RwLock<StealthConfig>>,
    proto_flags: Arc<ProtocolFlags>,
) -> Result<usize> {
    let mut hooked = 0usize;

    // 1. Entity packets (zero-allocation VarInt fast-path).
    for &pkt_name in ENTITY_VARINT_PACKETS {
        if let Ok(id) = network::packet_id(packet_state::PLAY, true, pkt_name) {
            let m = Arc::clone(&matrix);
            let flags = Arc::clone(&proto_flags);
            network::listen(true, packet_state::PLAY, id)
                .priority(Priority::HIGH)
                .ignore_cancelled()
                .handle(move |packet| {
                    if packet.is_broadcast()
                        || !m.has_any_uuid_rules()
                        || !m.is_enabled()
                        || !flags.entity_suppression.load(Ordering::Relaxed)
                    {
                        return Ok(());
                    }
                    if let Some(eid) = peek_leading_entity_id(packet.body())
                        && matches!(
                            decide_entity_packet(&m, packet.player(), eid, true),
                            FilterDecision::Cancel
                        )
                    {
                        packet.cancel();
                    }
                    Ok(())
                })?;
            hooked += 1;
        }
    }

    // 2. `take_item_entity` (collector_entity_id is 2nd VarInt).
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:take_item_entity") {
        let m = Arc::clone(&matrix);
        let flags = Arc::clone(&proto_flags);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast()
                    || !m.has_any_uuid_rules()
                    || !m.is_enabled()
                    || !flags.entity_suppression.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                if let Some(collector) = peek_second_varint_entity_id(packet.body())
                    && matches!(
                        decide_entity_packet(&m, packet.player(), collector, true),
                        FilterDecision::Cancel
                    )
                {
                    packet.cancel();
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 3. `sound_entity` (entity-attached sound -> direct entity_id lookup).
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:sound_entity") {
        let m = Arc::clone(&matrix);
        let flags = Arc::clone(&proto_flags);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast()
                    || !m.has_any_uuid_rules()
                    || !m.is_enabled()
                    || !flags.sound_suppression.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                if let Ok(val) = packet.value()
                    && let Some(eid) = val
                        .get("entity_id")
                        .or_else(|| val.get("id"))
                        .and_then(Nbt::as_i64)
                        .and_then(|v| i32::try_from(v).ok())
                    && matches!(
                        decide_entity_packet(&m, packet.player(), eid, true),
                        FilterDecision::Cancel
                    )
                {
                    packet.cancel();
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 4. Spatial sound packets (`minecraft:sound`).
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:sound") {
        let m = Arc::clone(&matrix);
        let sp = Arc::clone(&spatial);
        let cfg = Arc::clone(&config);
        let flags = Arc::clone(&proto_flags);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast()
                    || !m.has_any_uuid_rules()
                    || !m.is_enabled()
                    || !flags.sound_suppression.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                let proto: ProtocolStealthConfig = cfg.read().visibility.protocol;
                if let Ok(val) = packet.value()
                    && let Some(origin) = extract_packet_coords(&val, true)
                    && matches!(
                        decide_spatial_packet(
                            &m,
                            &sp,
                            packet.player(),
                            origin,
                            proto.sound_radius,
                            true,
                            Instant::now(),
                        ),
                        FilterDecision::Cancel
                    )
                {
                    packet.cancel();
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 5. Spatial particle packets (`minecraft:level_particles`).
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:level_particles") {
        let m = Arc::clone(&matrix);
        let sp = Arc::clone(&spatial);
        let cfg = Arc::clone(&config);
        let flags = Arc::clone(&proto_flags);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast()
                    || !m.has_any_uuid_rules()
                    || !m.is_enabled()
                    || !flags.particle_suppression.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                let proto: ProtocolStealthConfig = cfg.read().visibility.protocol;
                if let Ok(val) = packet.value()
                    && let Some(origin) = extract_packet_coords(&val, false)
                    && matches!(
                        decide_spatial_packet(
                            &m,
                            &sp,
                            packet.player(),
                            origin,
                            proto.particle_radius,
                            true,
                            Instant::now(),
                        ),
                        FilterDecision::Cancel
                    )
                {
                    packet.cancel();
                }
                Ok(())
            })?;
        hooked += 1;
    }

    // 6. Tablist packet (`minecraft:player_info_update`).
    if let Ok(id) = network::packet_id(packet_state::PLAY, true, "minecraft:player_info_update") {
        let m = Arc::clone(&matrix);
        let flags = Arc::clone(&proto_flags);
        network::listen(true, packet_state::PLAY, id)
            .priority(Priority::HIGH)
            .ignore_cancelled()
            .handle(move |packet| {
                if packet.is_broadcast()
                    || !m.has_any_uuid_rules()
                    || !m.is_enabled()
                    || !flags.tablist_suppression.load(Ordering::Relaxed)
                {
                    return Ok(());
                }
                if let Ok(val) = packet.value() {
                    match decide_player_info_packet(&m, packet.player(), &val, true) {
                        FilterDecision::Allow => {}
                        FilterDecision::Cancel => packet.cancel(),
                        FilterDecision::Rewrite(filtered) => {
                            let _ = packet.set_value(&filtered);
                        }
                    }
                }
                Ok(())
            })?;
        hooked += 1;
    }

    Ok(hooked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 10, lo: n }
    }

    fn vec3(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3 { x, y, z }
    }

    #[test]
    fn varint_fast_path_decodes_entity_ids() {
        // Packet ID = 1 (0x01), entity_id = 300 (0xAC 0x02), collector_id = 42 (0x2A).
        let raw = [0x01u8, 0xAC, 0x02, 0x2A];
        assert_eq!(peek_leading_entity_id(&raw), Some(300));
        assert_eq!(peek_second_varint_entity_id(&raw), Some(42));
        assert_eq!(peek_leading_entity_id(&[]), None);
    }

    #[test]
    fn entity_packet_filter_suppresses_only_for_hidden_viewers() {
        let m = StealthMatrix::new(true);
        let target = uid(1);
        let hidden_viewer = uid(2);
        let normal_viewer = uid(3);
        m.register_online_player(target, "Target", Some(555), false);
        m.register_online_player(hidden_viewer, "ViewerA", Some(556), false);
        m.register_online_player(normal_viewer, "ViewerB", Some(557), false);
        m.hide_pair("Target", "ViewerA");

        assert_eq!(
            decide_entity_packet(&m, hidden_viewer, 555, true),
            FilterDecision::Cancel
        );
        assert_eq!(
            decide_entity_packet(&m, normal_viewer, 555, true),
            FilterDecision::Allow
        );
        // Non-player entity ID is always allowed.
        assert_eq!(
            decide_entity_packet(&m, hidden_viewer, 9999, true),
            FilterDecision::Allow
        );
        // Toggle off -> allowed.
        assert_eq!(
            decide_entity_packet(&m, hidden_viewer, 555, false),
            FilterDecision::Allow
        );
    }

    #[test]
    fn spatial_sound_and_particle_filter_attributes_nearest_emitter() {
        let m = StealthMatrix::new(true);
        let sp = SpatialRegistry::new();
        let world = WorldHandle {
            index: 1,
            generation: 1,
        };
        let hidden = uid(1);
        let viewer = uid(2);
        let friend = uid(3);

        m.register_online_player(hidden, "Ghost", Some(10), false);
        m.register_online_player(viewer, "Observer", Some(11), false);
        m.register_online_player(friend, "Friend", Some(12), false);
        m.hide_pair("Ghost", "Observer");

        sp.update_position(hidden, world, vec3(10.0, 64.0, 10.0));
        sp.update_position(viewer, world, vec3(20.0, 64.0, 10.0));
        sp.update_position(friend, world, vec3(30.0, 64.0, 10.0));

        let now = Instant::now();
        // Sound right on top of Ghost -> suppressed for Observer, allowed for Friend.
        assert_eq!(
            decide_spatial_packet(&m, &sp, viewer, vec3(10.2, 64.0, 10.0), 16.0, true, now),
            FilterDecision::Cancel
        );
        assert_eq!(
            decide_spatial_packet(&m, &sp, friend, vec3(10.2, 64.0, 10.0), 16.0, true, now),
            FilterDecision::Allow
        );
        // Sound right on top of Observer (own footstep) -> NOT suppressed!
        assert_eq!(
            decide_spatial_packet(&m, &sp, viewer, vec3(20.1, 64.0, 10.0), 16.0, true, now),
            FilterDecision::Allow
        );
        // Sound right on top of Friend -> NOT suppressed for Observer!
        assert_eq!(
            decide_spatial_packet(&m, &sp, viewer, vec3(30.0, 64.0, 10.0), 16.0, true, now),
            FilterDecision::Allow
        );
    }

    #[test]
    fn tablist_filter_strips_hidden_entries_and_rewrites_or_cancels() {
        let m = StealthMatrix::new(true);
        let hidden = uid(1);
        let visible = uid(2);
        let viewer = uid(3);
        m.register_online_player(hidden, "Hidden", Some(1), false);
        m.register_online_player(visible, "Visible", Some(2), false);
        m.register_online_player(viewer, "Viewer", Some(3), false);
        m.hide_pair("Hidden", "Viewer");

        // Mixed packet: one hidden + one visible -> Rewrite with only visible.
        let mixed = Compound::new()
            .with("actions", Nbt::List(vec![Nbt::from("add_player")]))
            .with(
                "entries",
                Nbt::List(vec![
                    Nbt::Compound(
                        Compound::new()
                            .with("id", Nbt::uuid(hidden))
                            .with("name", "Hidden"),
                    ),
                    Nbt::Compound(
                        Compound::new()
                            .with("id", Nbt::uuid(visible))
                            .with("name", "Visible"),
                    ),
                ]),
            );
        match decide_player_info_packet(&m, viewer, &mixed, true) {
            FilterDecision::Rewrite(out) => {
                let entries = out.get("entries").and_then(Nbt::as_list).expect("entries");
                assert_eq!(entries.len(), 1);
                let id = entries[0]
                    .as_compound()
                    .and_then(|c| c.get("id"))
                    .and_then(Nbt::as_uuid);
                assert_eq!(id.map(Uuid::to_u128), Some(visible.to_u128()));
            }
            other => panic!("expected Rewrite, got {other:?}"),
        }

        // Single-entry packet for hidden player -> Cancel completely.
        let only_hidden = Compound::new()
            .with("actions", Nbt::List(vec![Nbt::from("add_player")]))
            .with(
                "entries",
                Nbt::List(vec![Nbt::Compound(
                    Compound::new()
                        .with("id", Nbt::uuid(hidden))
                        .with("name", "Hidden"),
                )]),
            );
        assert_eq!(
            decide_player_info_packet(&m, viewer, &only_hidden, true),
            FilterDecision::Cancel
        );

        // Viewer who CAN see `hidden` -> Allow untouched.
        assert_eq!(
            decide_player_info_packet(&m, visible, &only_hidden, true),
            FilterDecision::Allow
        );
    }
}
