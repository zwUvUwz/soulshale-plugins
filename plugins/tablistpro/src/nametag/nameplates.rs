//! Optional client bridge to `nieko.nameplates.v1` (shift-font graphic backgrounds) and
//! lightweight floating **Chat Bubbles** (`minecraft:text_display`) integrated directly into
//! `tablistpro::nametag` so there is only **one** owner for overhead player displays.
//!
//! When `nieko` is absent, all helpers degrade gracefully to plain text — keeping `tablistpro`
//! **100% standalone** and safe for the public `zwUvUwz/soulshale-plugins` repository.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};

use abi_support::service::{self, ServiceHeader, ServiceTable};
use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_abi::{Status, Str, StrBuf, Uuid, status};
use soulshale_plugin::packets;
use soulshale_plugin::prelude::*;

use super::config::Billboard;
use super::manager::{DisplayPacketState, build_display_data_packet, set_passengers_packet};

/// Service ID published by `nieko::nameplates`.
pub const SERVICE_NIEKO_NAMEPLATES_V1: &str = "nieko.nameplates.v1";

/// Service ID published by `morphdisguise` (optional runtime lookup).
pub const SERVICE_MORPHDISGUISE_V1: &str = "morphdisguise.v1";

/// ABI mirror of `morphdisguise::service::MorphDisguiseServiceV1` (optional runtime lookup).
#[repr(C)]
#[derive(Debug)]
struct MorphDisguiseTableV1 {
    header: ServiceHeader,
    is_disguised: extern "C" fn(target: Uuid, out_disguised: *mut soulshale_abi::Bool) -> Status,
}

// SAFETY: Leading fields match `morphdisguise.v1` (`ServiceHeader` at offset 0 + `is_disguised`).
unsafe impl ServiceTable for MorphDisguiseTableV1 {
    const NAME: &'static str = SERVICE_MORPHDISGUISE_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Queries optional `morphdisguise.v1::is_disguised(player)`.
/// Returns `false` cleanly when `morphdisguise` is not installed.
#[must_use]
pub fn is_player_disguised(player: Uuid) -> bool {
    let Ok(Some(table)) = service::find::<MorphDisguiseTableV1>() else {
        return false;
    };
    let mut flag: soulshale_abi::Bool = 0;
    let rc = (table.is_disguised)(player, &raw mut flag);
    rc == status::OK && flag != 0
}

/// ABI mirror of `nieko::nameplates::NiekoNameplatesServiceV1` (optional runtime lookup).
#[repr(C)]
#[derive(Debug)]
struct NiekoNameplatesTableV1 {
    header: ServiceHeader,
    measure_width: unsafe extern "C" fn(text: Str, out_px: *mut f32) -> Status,
    shift_pixels: unsafe extern "C" fn(offset_px: i32, out: *mut StrBuf) -> Status,
    format_background: unsafe extern "C" fn(bg_id: Str, text: Str, out: *mut StrBuf) -> Status,
}

// SAFETY: Layout matches `nieko.nameplates.v1` (`ServiceHeader` at offset 0 + `extern "C"` fns).
unsafe impl ServiceTable for NiekoNameplatesTableV1 {
    const NAME: &'static str = SERVICE_NIEKO_NAMEPLATES_V1;
    const VERSION: u32 = 1;

    fn header(&self) -> &ServiceHeader {
        &self.header
    }
}

/// Wraps `text` inside graphic background `bg_id` via `nieko.nameplates.v1` if available.
/// Returns `text` unchanged when `nieko` is not installed or `bg_id` is missing.
#[must_use]
pub fn format_with_background(bg_id: &str, text: &str) -> String {
    if bg_id.is_empty() || text.is_empty() {
        return text.to_owned();
    }
    let Ok(Some(table)) = service::find::<NiekoNameplatesTableV1>() else {
        return text.to_owned();
    };
    let mut storage = vec![0u8; 256.max(text.len().saturating_add(128))];
    let mut out = StrBuf {
        ptr: storage.as_mut_ptr(),
        cap: storage.len(),
        len: 0,
    };
    let bg_str = Str {
        ptr: bg_id.as_ptr(),
        len: bg_id.len(),
    };
    let txt_str = Str {
        ptr: text.as_ptr(),
        len: text.len(),
    };
    // SAFETY: Caller owns valid `storage` buffer and valid UTF-8 slices for the call duration.
    let mut rc = unsafe { (table.format_background)(bg_str, txt_str, &raw mut out) };
    if rc == status::BUFFER_TOO_SMALL && out.len > storage.len() && out.len <= 8192 {
        storage.resize(out.len, 0);
        out.ptr = storage.as_mut_ptr();
        out.cap = storage.len();
        out.len = 0;
        // SAFETY: Resized buffer fits the exact required length reported by the producer.
        rc = unsafe { (table.format_background)(bg_str, txt_str, &raw mut out) };
    }
    if rc != status::OK {
        return text.to_owned();
    }
    let slice = &storage[..out.len.min(storage.len())];
    String::from_utf8_lossy(slice).into_owned()
}

/// Optional **Chat Bubbles** configuration (loaded from `chatBubbles:` in `nametags.yml` / `settings.yml`).
#[derive(Clone, Debug, PartialEq)]
pub struct ChatBubbleConfig {
    /// Enable floating chat bubbles above speakers (default `false` — opt-in).
    pub enabled: bool,
    /// Optional `nieko.nameplates.v1` background ID (empty = translucent dark background).
    pub background: String,
    /// Vertical offset above the player's nametag anchor (blocks).
    pub y_offset: f32,
    /// Base duration in ticks (20t = 1s).
    pub stay_ticks: u64,
    /// Extra ticks per visible character (`duration = min(max_stay_ticks, stay + len * per_char)`).
    pub ticks_per_char: u64,
    /// Maximum bubble lifetime in ticks.
    pub max_stay_ticks: u64,
    /// Max characters before truncating with `...`.
    pub max_chars: usize,
    /// Max horizontal distance (blocks) for nearby viewers.
    pub max_distance: f64,
}

impl Default for ChatBubbleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            background: String::new(),
            y_offset: 1.25,
            stay_ticks: 80,
            ticks_per_char: 2,
            max_stay_ticks: 200,
            max_chars: 96,
            max_distance: 32.0,
        }
    }
}

impl ChatBubbleConfig {
    /// Computes bubble lifetime in ticks for a message of `char_len` characters.
    #[must_use]
    pub fn duration_ticks_for(&self, char_len: usize) -> u64 {
        let extra = (char_len as u64).saturating_mul(self.ticks_per_char);
        self.stay_ticks.saturating_add(extra).min(self.max_stay_ticks)
    }

    /// Clamps `msg` cleanly on a UTF-8 char boundary to `max_chars`.
    #[must_use]
    pub fn truncate_message(&self, msg: &str) -> String {
        let trimmed = msg.trim();
        if trimmed.chars().count() <= self.max_chars {
            return trimmed.to_owned();
        }
        let mut out: String = trimmed.chars().take(self.max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

/// Active chat bubble spawned for one speaker.
#[derive(Clone, Debug)]
struct ActiveBubble {
    entity_id: i32,
    expires_at_tick: u64,
    viewers: Vec<u128>,
}

/// Lightweight clientbound Chat Bubble coordinator attached to `tablistpro`.
#[derive(Debug)]
pub struct ChatBubbleManager {
    config: RwLock<ChatBubbleConfig>,
    active: DashMap<u128, ActiveBubble>,
    next_entity_id: AtomicI32,
}

/// Dedicated synthetic entity ID range separate from nametag lines (`1_900_000_000`).
const BUBBLE_ENTITY_ID_BASE: i32 = 2_060_000_000;
const BUBBLE_ENTITY_ID_WRAP: i32 = 2_100_000_000;

impl Default for ChatBubbleManager {
    fn default() -> Self {
        Self::new(ChatBubbleConfig::default())
    }
}

impl ChatBubbleManager {
    /// Creates a new bubble manager with `cfg`.
    #[must_use]
    pub fn new(cfg: ChatBubbleConfig) -> Self {
        Self {
            config: RwLock::new(cfg),
            active: DashMap::new(),
            next_entity_id: AtomicI32::new(BUBBLE_ENTITY_ID_BASE),
        }
    }

    /// Returns a snapshot of the active bubble config.
    #[must_use]
    pub fn config(&self) -> ChatBubbleConfig {
        self.config.read().clone()
    }

    /// Updates the bubble config atomically (e.g. on `/ntd reload`).
    pub fn set_config(&self, cfg: ChatBubbleConfig) {
        *self.config.write() = cfg;
    }

    fn alloc_id(&self) -> i32 {
        self.next_entity_id
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(if cur >= BUBBLE_ENTITY_ID_WRAP - 1 {
                    BUBBLE_ENTITY_ID_BASE
                } else {
                    cur + 1
                })
            })
            .unwrap_or(BUBBLE_ENTITY_ID_BASE)
    }

    /// Displays a temporary chat bubble above `speaker` for nearby tracked viewers,
    /// preserving each viewer's mounted nametag `text_display` entities!
    /// Returns the newly spawned bubble entity ID (if any).
    pub fn show_bubble(
        &self,
        speaker: Uuid,
        speaker_net_id: i32,
        raw_message: &str,
        current_tick: u64,
        per_viewer_passengers: Vec<(Uuid, Vec<i32>)>,
    ) -> Option<i32> {
        let cfg = self.config();
        if !cfg.enabled || per_viewer_passengers.is_empty() {
            return None;
        }
        let clean = cfg.truncate_message(raw_message);
        if clean.is_empty() {
            return None;
        }
        // Replace any previous bubble from this speaker cleanly (preserving nametags!).
        self.despawn_for(speaker, speaker_net_id, &per_viewer_passengers);

        let formatted = format_with_background(&cfg.background, &clean);
        let used_graphic_bg = !cfg.background.is_empty() && formatted != clean;
        let text = Text::plain(formatted);
        let bg_argb = if used_graphic_bg {
            0
        } else {
            0x6600_0000i32
        };
        let state = DisplayPacketState {
            text,
            translation: [0.0, cfg.y_offset, 0.0],
            scale: [1.0, 1.0, 1.0],
            billboard: Billboard::Center,
            view_range: (cfg.max_distance / 64.0).clamp(0.1, 2.0) as f32,
            background_argb: bg_argb,
            opacity: 255,
            flags: 0x01, // shadowed
            line_width: 220,
        };
        let eid = self.alloc_id();
        let Ok(spawn_data_pkt) = build_display_data_packet(eid, &state) else {
            return None;
        };
        let add_pkt = packets::add_entity(
            eid,
            abi_support::ffi::uuid_from_bytes(*uuid::Uuid::new_v4().as_bytes()),
            "minecraft:text_display",
            Vec3 { x: 0.0, y: 0.0, z: 0.0 },
        )
        .build();

        let mut sent_to = Vec::with_capacity(per_viewer_passengers.len());
        for (v, base_pass) in per_viewer_passengers {
            let mut mounted = base_pass;
            mounted.push(eid);
            let pass_pkt = set_passengers_packet(speaker_net_id, &mounted);
            let _ = add_pkt.send(v);
            let _ = spawn_data_pkt.send(v);
            let _ = pass_pkt.send(v);
            sent_to.push(v.to_u128());
        }
        let duration = cfg.duration_ticks_for(clean.chars().count());
        self.active.insert(
            speaker.to_u128(),
            ActiveBubble {
                entity_id: eid,
                expires_at_tick: current_tick.saturating_add(duration),
                viewers: sent_to,
            },
        );
        Some(eid)
    }

    /// Expires finished bubbles, returning expired speaker UUIDs so `NameTagManager` clears
    /// `active_bubble_id` while restoring each viewer's exact nametag passengers!
    pub fn tick(
        &self,
        current_tick: u64,
        passenger_lookup: &HashMap<u128, (i32, HashMap<u128, Vec<i32>>)>,
    ) -> Vec<Uuid> {
        if self.active.is_empty() {
            return Vec::new();
        }
        let expired: Vec<u128> = self
            .active
            .iter()
            .filter(|e| current_tick >= e.expires_at_tick)
            .map(|e| *e.key())
            .collect();
        let mut cleared = Vec::with_capacity(expired.len());
        for key in expired {
            if let Some((_, bubble)) = self.active.remove(&key) {
                let rm = packets::remove_entities(&[bubble.entity_id]);
                let entry = passenger_lookup.get(&key);
                for v_u128 in bubble.viewers {
                    let v = Uuid::from_u128(v_u128);
                    let _ = rm.send(v);
                    if let Some((net_id, by_viewer)) = entry {
                        let base = by_viewer.get(&v_u128).map_or(&[][..], Vec::as_slice);
                        let _ = set_passengers_packet(*net_id, base).send(v);
                    }
                }
                cleared.push(Uuid::from_u128(key));
            }
        }
        cleared
    }

    /// Removes a speaker's active bubble immediately (leave/death/replace), restoring each
    /// viewer's exact nametag passengers.
    pub fn despawn_for(
        &self,
        speaker: Uuid,
        speaker_net_id: i32,
        per_viewer_restore: &[(Uuid, Vec<i32>)],
    ) {
        if let Some((_, bubble)) = self.active.remove(&speaker.to_u128()) {
            let rm = packets::remove_entities(&[bubble.entity_id]);
            for v_u128 in bubble.viewers {
                let v = Uuid::from_u128(v_u128);
                let _ = rm.send(v);
                if speaker_net_id != 0 {
                    let base = per_viewer_restore
                        .iter()
                        .find(|(u, _)| u.to_u128() == v_u128)
                        .map_or(&[][..], |(_, p)| p.as_slice());
                    let _ = set_passengers_packet(speaker_net_id, base).send(v);
                }
            }
        }
    }

    /// Removes a leaving player from every active bubble's viewer list.
    pub fn remove_viewer(&self, viewer: Uuid) {
        let vk = viewer.to_u128();
        for mut entry in self.active.iter_mut() {
            entry.viewers.retain(|&u| u != vk);
        }
    }

    /// Removes all active bubbles AND restores each viewer's exact nametag passengers.
    pub fn shutdown_and_restore(
        &self,
        passenger_lookup: &HashMap<u128, (i32, HashMap<u128, Vec<i32>>)>,
    ) {
        let entries: Vec<(u128, ActiveBubble)> = self
            .active
            .iter()
            .map(|e| (*e.key(), e.value().clone()))
            .collect();
        self.active.clear();
        for (speaker_key, bubble) in entries {
            let rm = packets::remove_entities(&[bubble.entity_id]);
            let restore_entry = passenger_lookup.get(&speaker_key);
            for v_u128 in bubble.viewers {
                let v = Uuid::from_u128(v_u128);
                let _ = rm.send(v);
                if let Some((net_id, by_viewer)) = restore_entry
                    && *net_id != 0
                {
                    let base = by_viewer.get(&v_u128).map_or(&[][..], Vec::as_slice);
                    let _ = set_passengers_packet(*net_id, base).send(v);
                }
            }
        }
    }

    /// Clears all active bubbles on plugin shutdown.
    pub fn shutdown(&self) {
        let entries: Vec<ActiveBubble> = self.active.iter().map(|e| e.value().clone()).collect();
        self.active.clear();
        for bubble in entries {
            let rm = packets::remove_entities(&[bubble.entity_id]);
            for v_u128 in bubble.viewers {
                let _ = rm.send(Uuid::from_u128(v_u128));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubble_config_truncates_and_caps_duration_cleanly() {
        let cfg = ChatBubbleConfig {
            enabled: true,
            stay_ticks: 60,
            ticks_per_char: 2,
            max_stay_ticks: 100,
            max_chars: 12,
            ..ChatBubbleConfig::default()
        };
        assert_eq!(cfg.duration_ticks_for(10), 80);
        assert_eq!(cfg.duration_ticks_for(50), 100);
        assert_eq!(cfg.truncate_message("Xin chào bạn bè!"), "Xin chào ...");
        assert_eq!(cfg.truncate_message("Hello"), "Hello");
    }

    #[test]
    fn format_with_background_degrades_gracefully_without_nieko() {
        assert_eq!(format_with_background("dark_pill", "Hello"), "Hello");
        assert_eq!(format_with_background("", "Hello"), "Hello");
    }
}
