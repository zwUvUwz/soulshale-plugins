//! Shulker box item recognition (all 17 variants), Vanilla 1.21 `minecraft:container`
//! component SNBT codec, and strict anti-dupe session lock state machine.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use abi_support::menu::PlayerKey;
use parking_lot::RwLock;
use soulshale_plugin::Uuid;
use soulshale_plugin::abi::events::click;
use uuid::Uuid as StdUuid;

/// Number of slots inside every shulker box.
pub const SHULKER_SLOTS: usize = 27;

/// All 17 Vanilla shulker box item IDs (undyed + 16 dyed variants).
pub const SHULKER_BOX_IDS: &[&str] = &[
    "minecraft:shulker_box",
    "minecraft:white_shulker_box",
    "minecraft:orange_shulker_box",
    "minecraft:magenta_shulker_box",
    "minecraft:light_blue_shulker_box",
    "minecraft:yellow_shulker_box",
    "minecraft:lime_shulker_box",
    "minecraft:pink_shulker_box",
    "minecraft:gray_shulker_box",
    "minecraft:light_gray_shulker_box",
    "minecraft:cyan_shulker_box",
    "minecraft:purple_shulker_box",
    "minecraft:blue_shulker_box",
    "minecraft:brown_shulker_box",
    "minecraft:green_shulker_box",
    "minecraft:red_shulker_box",
    "minecraft:black_shulker_box",
];

/// Returns `true` if `item_id` is any of the 17 Vanilla shulker box variants.
/// Accepts both namespaced (`minecraft:red_shulker_box`) and bare (`red_shulker_box`) IDs.
#[must_use]
pub fn is_shulker_box_id(item_id: &str) -> bool {
    let lower = item_id.trim().to_ascii_lowercase();
    let normalized = if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    };
    SHULKER_BOX_IDS.contains(&normalized.as_str())
}

/// One slot entry in a Vanilla 1.21 `minecraft:container` data component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerSlotEntry {
    /// Slot index inside the shulker box (`0..27`).
    pub slot: u8,
    /// Full item SNBT compound (e.g. `{id:"minecraft:diamond",count:5}`).
    pub item_snbt: String,
}

/// Encodes non-empty slot entries into a Vanilla 1.21 `minecraft:container` SNBT list.
/// Returns an empty string when there are no items (which removes the component in Soulshale).
#[must_use]
pub fn encode_container_snbt(entries: &[ContainerSlotEntry]) -> String {
    let mut parts = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.slot >= SHULKER_SLOTS as u8 {
            continue;
        }
        let item = entry.item_snbt.trim();
        if item.is_empty() {
            continue;
        }
        parts.push(format!("{{item:{item},slot:{}}}", entry.slot));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("[{}]", parts.join(","))
    }
}

/// Decodes a Vanilla 1.21 `minecraft:container` SNBT list into slot entries (`0..27`).
/// Tolerates whitespace, field ordering (`{slot:0,item:{...}}` or `{item:{...},slot:0}`),
/// nested braces/brackets inside item components, and quoted strings with escaped characters.
#[must_use]
pub fn decode_container_snbt(snbt: &str) -> Vec<ContainerSlotEntry> {
    let trimmed = snbt.trim();
    if trimmed.is_empty() || trimmed == "[]" {
        return Vec::new();
    }
    let Some(list_inner) = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for element in split_top_level(list_inner, ',') {
        let elem = element.trim();
        let Some(obj_inner) = elem.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            continue;
        };
        let mut slot: Option<u8> = None;
        let mut item_snbt: Option<String> = None;

        for field in split_top_level(obj_inner, ',') {
            let Some((raw_k, raw_v)) = split_once_top_level(field, ':') else {
                continue;
            };
            let key = raw_k.trim().trim_matches('"').trim_matches('\'');
            let val = raw_v.trim();
            match key {
                "slot" => {
                    let clean = val
                        .trim_end_matches(['b', 'B', 's', 'S', 'i', 'I', 'l', 'L'])
                        .trim();
                    if let Ok(parsed) = clean.parse::<u8>()
                        && parsed < SHULKER_SLOTS as u8
                    {
                        slot = Some(parsed);
                    }
                }
                "item" if val.starts_with('{') && val.ends_with('}') => {
                    item_snbt = Some(val.to_owned());
                }
                _ => {}
            }
        }

        if let (Some(slot), Some(item_snbt)) = (slot, item_snbt) {
            out.push(ContainerSlotEntry { slot, item_snbt });
        }
    }

    out.sort_by_key(|e| e.slot);
    out
}

/// Splits `input` by `delim` only at nesting depth 0 (outside `{...}`, `[...]`, and quotes).
fn split_top_level(input: &str, delim: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth_brace = 0usize;
    let mut depth_bracket = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut start = 0usize;

    for (idx, ch) in input.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => depth_brace += 1,
            '}' => depth_brace = depth_brace.saturating_sub(1),
            '[' => depth_bracket += 1,
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            c if c == delim && depth_brace == 0 && depth_bracket == 0 => {
                parts.push(&input[start..idx]);
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if start <= input.len() {
        let tail = &input[start..];
        if !tail.trim().is_empty() {
            parts.push(tail);
        }
    }
    parts
}

/// Splits `input` at the first `delim` occurring outside quotes and brackets.
fn split_once_top_level(input: &str, delim: char) -> Option<(&str, &str)> {
    let mut depth_brace = 0usize;
    let mut depth_bracket = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in input.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => depth_brace += 1,
            '}' => depth_brace = depth_brace.saturating_sub(1),
            '[' => depth_bracket += 1,
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            c if c == delim && depth_brace == 0 && depth_bracket == 0 => {
                return Some((&input[..idx], &input[idx + ch.len_utf8()..]));
            }
            _ => {}
        }
    }
    None
}

/// Where the locked shulker box resides in the player's inventory (`ENTITY` holder indices 0..=40).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShulkerSourceSlot {
    /// Vanilla player inventory index (`0..=8` hotbar, `9..=35` main, `40` offhand).
    pub inv_slot: u32,
}

impl ShulkerSourceSlot {
    /// Maps a player inventory slot index (`0..=40`) to the corresponding slot index inside
    /// an open 27-slot chest menu view (`27..=62` for main+hotbar; `None` for offhand/armor).
    ///
    /// Vanilla chest menu layout (top = 27 slots):
    /// - Menu `27..=53` -> player main inventory `9..=35`
    /// - Menu `54..=62` -> player hotbar `0..=8`
    #[must_use]
    pub const fn to_chest_menu_slot(self) -> Option<u32> {
        match self.inv_slot {
            0..=8 => Some(54 + self.inv_slot),
            9..=35 => Some(27 + (self.inv_slot - 9)),
            _ => None,
        }
    }

    /// If `self` is a hotbar slot (`0..=8`), returns the number-key `button` index.
    #[must_use]
    pub const fn hotbar_button(self) -> Option<i32> {
        if self.inv_slot < 9 {
            Some(self.inv_slot as i32)
        } else if self.inv_slot == 40 {
            Some(40)
        } else {
            None
        }
    }
}

/// Anti-dupe lock metadata for one currently open shulker viewing session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShulkerLock {
    /// Unique identifier for this shulker box instance (persisted on item PDC `axshulkers:uuid`).
    pub shulker_uuid: StdUuid,
    /// Player inventory slot holding the locked shulker box.
    pub source_slot: ShulkerSourceSlot,
    /// Item ID of the locked shulker box (e.g. `minecraft:purple_shulker_box`).
    pub shulker_item_id: String,
    /// Whether the player has permission to modify contents (`shulkerview.modify`).
    pub can_modify: bool,
    /// Whether the player was in creative mode when opened.
    pub creative_mode: bool,
    /// Initial snapshot of `minecraft:container` SNBT when opened.
    pub initial_container_snbt: String,
}

impl ShulkerLock {
    /// Returns `true` if the given chest-menu click would move, swap, throw, or otherwise
    /// touch the locked shulker box slot itself.
    #[must_use]
    pub fn blocks_locked_slot_click(&self, slot: i32, click_type: u32, button: i32) -> bool {
        if let Some(locked_menu_slot) = self.source_slot.to_chest_menu_slot()
            && slot == locked_menu_slot as i32
        {
            return true;
        }
        if click_type == click::SWAP
            && let Some(locked_btn) = self.source_slot.hotbar_button()
            && button == locked_btn
        {
            return true;
        }
        if click_type == click::PICKUP_ALL && self.source_slot.to_chest_menu_slot().is_some() {
            return true;
        }
        false
    }

    /// Returns `true` if a drag touches the locked shulker box slot.
    #[must_use]
    pub fn blocks_locked_slot_drag(&self, slots: &[i32]) -> bool {
        self.source_slot
            .to_chest_menu_slot()
            .is_some_and(|locked| slots.contains(&(locked as i32)))
    }
}

/// Pure decision enum for whether placing/moving an item into the open shulker view is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemInsertVerdict {
    /// Allowed to be placed inside the shulker box.
    Allow,
    /// Blocked because shulker boxes cannot be nested inside shulker boxes.
    BlockedNestedShulker,
    /// Blocked because the item matches a rule in `config.yml -> blacklisted-items`.
    BlockedBlacklisted,
    /// Blocked because the viewer lacks `shulkerview.modify`.
    BlockedReadOnly,
}

/// Validates whether an item may be placed inside an open shulker box.
#[must_use]
pub fn validate_item_insert(
    can_modify: bool,
    item_id: &str,
    is_blacklisted: bool,
) -> ItemInsertVerdict {
    if !can_modify {
        return ItemInsertVerdict::BlockedReadOnly;
    }
    if is_shulker_box_id(item_id) {
        return ItemInsertVerdict::BlockedNestedShulker;
    }
    if is_blacklisted {
        return ItemInsertVerdict::BlockedBlacklisted;
    }
    ItemInsertVerdict::Allow
}

/// Thread-safe anti-dupe lock registry preventing two players or two views from editing the
/// same shulker UUID simultaneously, plus tracking per-player open cooldowns.
#[derive(Debug, Default)]
pub struct AntiDupeGuard {
    /// Active locks keyed by shulker UUID -> owning player UUID.
    locked_shulkers: RwLock<HashMap<StdUuid, PlayerKey>>,
    /// Active open shulker metadata keyed by player UUID.
    player_locks: RwLock<HashMap<PlayerKey, ShulkerLock>>,
    /// Last open timestamp per player for cooldown enforcement.
    cooldowns: RwLock<HashMap<PlayerKey, Instant>>,
}

impl AntiDupeGuard {
    /// Creates an empty guard.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks whether `player` is still on cooldown. Returns remaining duration if blocked.
    #[must_use]
    pub fn remaining_cooldown(&self, player: Uuid, cooldown_ms: u64) -> Option<Duration> {
        if cooldown_ms == 0 {
            return None;
        }
        let guard = self.cooldowns.read();
        let last = guard.get(&PlayerKey::from(player))?;
        let window = Duration::from_millis(cooldown_ms);
        let elapsed = last.elapsed();
        if elapsed < window {
            Some(window - elapsed)
        } else {
            None
        }
    }

    /// Records that `player` opened a shulker box now.
    pub fn mark_opened(&self, player: Uuid) {
        self.cooldowns
            .write()
            .insert(PlayerKey::from(player), Instant::now());
    }

    /// Removes cached cooldown state for a disconnecting player.
    pub fn remove_cooldown(&self, player: Uuid) {
        self.cooldowns.write().remove(&PlayerKey::from(player));
    }

    /// Attempts to acquire an exclusive lock on `lock.shulker_uuid` for `player`.
    /// Fails if either the player already holds a lock or another player holds `shulker_uuid`.
    pub fn try_acquire(&self, player: Uuid, lock: ShulkerLock) -> Result<(), &'static str> {
        let pkey = PlayerKey::from(player);
        let mut p_locks = self.player_locks.write();
        if p_locks.contains_key(&pkey) {
            return Err("player already has a shulker open");
        }
        let mut s_locks = self.locked_shulkers.write();
        if s_locks.contains_key(&lock.shulker_uuid) {
            return Err("shulker box is already locked");
        }
        s_locks.insert(lock.shulker_uuid, pkey);
        p_locks.insert(pkey, lock);
        Ok(())
    }

    /// Releases the lock owned by `player`, returning its [`ShulkerLock`] if any.
    pub fn release_player(&self, player: Uuid) -> Option<ShulkerLock> {
        let pkey = PlayerKey::from(player);
        let lock = self.player_locks.write().remove(&pkey)?;
        let mut s_locks = self.locked_shulkers.write();
        if s_locks.get(&lock.shulker_uuid) == Some(&pkey) {
            s_locks.remove(&lock.shulker_uuid);
        }
        Some(lock)
    }

    /// Returns `true` if `player` currently holds an active shulker lock.
    #[must_use]
    pub fn has_player_lock(&self, player: Uuid) -> bool {
        self.player_locks
            .read()
            .contains_key(&PlayerKey::from(player))
    }

    /// Returns a cloned copy of `player`'s active lock, if any.
    #[must_use]
    pub fn get_lock(&self, player: Uuid) -> Option<ShulkerLock> {
        self.player_locks.read().get(&PlayerKey::from(player)).cloned()
    }

    /// Returns `true` if `shulker_uuid` is currently locked by any player.
    #[must_use]
    pub fn is_shulker_locked(&self, shulker_uuid: StdUuid) -> bool {
        self.locked_shulkers.read().contains_key(&shulker_uuid)
    }

    /// Number of currently active locks.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.player_locks.read().len()
    }

    /// Clears all locks (used on plugin disable).
    pub fn clear(&self) {
        self.player_locks.write().clear();
        self.locked_shulkers.write().clear();
    }
}
