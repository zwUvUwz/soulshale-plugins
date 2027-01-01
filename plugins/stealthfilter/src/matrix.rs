//! Lock-free asymmetric stealth visibility matrix (`DashMap` / `DashSet`),
//! identity/entity-ID registry, personal anti-abuse guards, and command stealth interception.
//!
//! Semantics (with `StealthGuard 1.5.0`):
//! - `pairs[target]` contains the set of viewers from whom `target` is hidden.
//!   Example: `pairs["NTTQUIEEN"] = ["+Betu_Sama"]` => `+Betu_Sama` CANNOT see `NTTQUIEEN`,
//!   while `NTTQUIEEN` CAN still see `+Betu_Sama` (asymmetric!).
//! - `all_hidden` contains targets hidden from EVERYONE (except bypass admins).
//! - `blind` contains viewers who CANNOT see ANY other player (except themselves).
//! - `bypass` (`stealthfilter.bypass` / `stealthfilter.see`) lets authorized admins see through
//!   all stealth rules unless they toggle bypass off.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dashmap::{DashMap, DashSet};
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::packets;
use soulshale_plugin::prelude::*;

use crate::config::{InterceptedCommandsConfig, StealthConfig, StealthData, VisibilityData};

/// Canonical hashable wrapper around Soulshale [`Uuid`] for lock-free `DashMap` keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UuidKey {
    /// Most significant 64 bits.
    pub hi: u64,
    /// Least significant 64 bits.
    pub lo: u64,
}

impl From<Uuid> for UuidKey {
    #[inline]
    fn from(u: Uuid) -> Self {
        Self { hi: u.hi, lo: u.lo }
    }
}

impl From<UuidKey> for Uuid {
    #[inline]
    fn from(k: UuidKey) -> Self {
        Self { hi: k.hi, lo: k.lo }
    }
}

/// Normalizes a Minecraft/Bedrock player name for case-insensitive matching.
#[inline]
pub fn normalize_name(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Snapshot of a single pairwise rule with display names preserved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairRule {
    /// Player being hidden.
    pub target: String,
    /// Viewer who cannot see `target`.
    pub viewer: String,
}

/// Result of checking personal anti-abuse rules before executing `/hide` or `/show`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AbuseCheck {
    /// Permitted.
    Allowed,
    /// Still on command cooldown; remaining seconds.
    Cooldown(u64),
    /// Currently combat-tagged from PvP; remaining seconds.
    CombatTagged(u64),
    /// Exceeded `personal.max-self-hides`.
    MaxSelfHidesReached(usize),
}

/// Result of checking an intercepted player command for stealth leaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandInterception {
    /// Command is allowed to execute normally.
    Allow,
    /// Command targets a player hidden from the executor; cancel and spoof `player-not-found`.
    Block {
        /// The hidden target name that caused interception.
        hidden_target: String,
    },
}

/// Lock-free asymmetric visibility matrix and identity registry.
#[derive(Debug)]
pub struct StealthMatrix {
    /// Master toggle (`visibility.enabled`).
    enabled: AtomicBool,
    /// Fast-path summary: `true` iff any UUID hide/all-hidden/blind rule is active.
    has_any_uuid_rules: AtomicBool,
    /// Case-preserving display name table (`lower_name -> display_name`).
    display_names: DashMap<String, String>,
    /// Name-based asymmetric pairs: `target_lower -> { viewer_lower, ... }`.
    hidden_from: DashMap<String, DashSet<String>>,
    /// Name-based global stealth set (`all-hidden`).
    hidden_from_all: DashSet<String>,
    /// Name-based blinded viewer set (`blind`).
    blinded: DashSet<String>,

    /// UUID-based hot-path mirrors synced automatically on login / rule mutation.
    uuid_hidden_from: DashMap<UuidKey, DashSet<UuidKey>>,
    uuid_hidden_from_all: DashSet<UuidKey>,
    uuid_blinded: DashSet<UuidKey>,
    /// Online admins currently exercising bypass vision (`stealthfilter.bypass` / `stealthfilter.see`).
    bypassing: DashSet<UuidKey>,

    /// Online player identity maps (`uuid <-> lower_name`) for O(1) resolution.
    uuid_to_name: DashMap<UuidKey, String>,
    name_to_uuid: DashMap<String, UuidKey>,
    /// Online player network entity ID maps (`entity_id <-> uuid`) for O(1) packet filtering.
    entity_id_to_uuid: DashMap<i32, UuidKey>,
    uuid_to_entity_id: DashMap<UuidKey, i32>,

    /// Personal anti-abuse state: command cooldown timestamps (`player_uuid -> Instant`).
    last_command_at: DashMap<UuidKey, Instant>,
    /// PvP combat-tag timestamps (`player_uuid -> Instant`).
    last_combat_at: DashMap<UuidKey, Instant>,
    /// Last whisper conversant (`player_uuid -> target_lower_name`) for `/r` interception.
    last_reply_target: DashMap<UuidKey, String>,
}

impl Default for StealthMatrix {
    fn default() -> Self {
        Self::new(true)
    }
}

impl StealthMatrix {
    /// Creates an empty stealth matrix with the given master enabled flag.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            has_any_uuid_rules: AtomicBool::new(false),
            display_names: DashMap::new(),
            hidden_from: DashMap::new(),
            hidden_from_all: DashSet::new(),
            blinded: DashSet::new(),
            uuid_hidden_from: DashMap::new(),
            uuid_hidden_from_all: DashSet::new(),
            uuid_blinded: DashSet::new(),
            bypassing: DashSet::new(),
            uuid_to_name: DashMap::new(),
            name_to_uuid: DashMap::new(),
            entity_id_to_uuid: DashMap::new(),
            uuid_to_entity_id: DashMap::new(),
            last_command_at: DashMap::new(),
            last_combat_at: DashMap::new(),
            last_reply_target: DashMap::new(),
        }
    }

    /// Returns whether the visibility engine is globally enabled.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Returns whether at least one UUID-level hide, all-hidden, or blind rule is active.
    #[inline]
    pub fn has_any_uuid_rules(&self) -> bool {
        self.has_any_uuid_rules.load(Ordering::Relaxed)
    }

    #[inline]
    fn refresh_has_any_uuid_rules(&self) {
        let active = !self.uuid_hidden_from_all.is_empty()
            || !self.uuid_blinded.is_empty()
            || !self.uuid_hidden_from.is_empty();
        self.has_any_uuid_rules.store(active, Ordering::Relaxed);
    }

    /// Sets the global visibility engine toggle.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Loads rules from [`VisibilityData`], inspired by all existing in-memory rules cleanly.
    pub fn load_from_data(&self, data: &VisibilityData) {
        self.hidden_from.clear();
        self.hidden_from_all.clear();
        self.blinded.clear();
        self.uuid_hidden_from.clear();
        self.uuid_hidden_from_all.clear();
        self.uuid_blinded.clear();

        for (target, viewers) in &data.pairs {
            let t_norm = normalize_name(target);
            if t_norm.is_empty() {
                continue;
            }
            self.remember_display_name(&t_norm, target);
            let set = self.hidden_from.entry(t_norm.clone()).or_default();
            for viewer in viewers {
                let v_norm = normalize_name(viewer);
                if v_norm.is_empty() || v_norm == t_norm {
                    continue;
                }
                self.remember_display_name(&v_norm, viewer);
                set.insert(v_norm);
            }
            if set.is_empty() {
                drop(set);
                self.hidden_from.remove(&t_norm);
            }
        }

        for target in &data.all_hidden {
            let t_norm = normalize_name(target);
            if !t_norm.is_empty() {
                self.remember_display_name(&t_norm, target);
                self.hidden_from_all.insert(t_norm);
            }
        }

        for viewer in &data.blind {
            let v_norm = normalize_name(viewer);
            if !v_norm.is_empty() {
                self.remember_display_name(&v_norm, viewer);
                self.blinded.insert(v_norm);
            }
        }

        self.rebuild_uuid_mirrors();
        self.refresh_has_any_uuid_rules();
    }

    /// Exports current visibility rules back into [`VisibilityData`] preserving canonical names.
    pub fn export_data(&self) -> VisibilityData {
        let mut pairs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for entry in &self.hidden_from {
            let target_display = self.display_name(entry.key());
            let mut viewers: Vec<String> = entry
                .value()
                .iter()
                .map(|v| self.display_name(v.key()))
                .collect();
            viewers.sort();
            viewers.dedup();
            if !viewers.is_empty() {
                pairs.insert(target_display, viewers);
            }
        }

        let mut all_hidden: Vec<String> = self
            .hidden_from_all
            .iter()
            .map(|k| self.display_name(k.key()))
            .collect();
        all_hidden.sort();
        all_hidden.dedup();

        let mut blind: Vec<String> = self
            .blinded
            .iter()
            .map(|k| self.display_name(k.key()))
            .collect();
        blind.sort();
        blind.dedup();

        VisibilityData {
            pairs,
            all_hidden,
            blind,
        }
    }

    /// Exports full [`StealthData`] combining visibility rules with trap-safety rosters.
    pub fn export_full_data(&self, trap_safety: crate::config::TrapSafetyData) -> StealthData {
        StealthData {
            data_version: 1,
            initialized: true,
            visibility: self.export_data(),
            trap_safety,
        }
    }

    fn remember_display_name(&self, norm: &str, original: &str) {
        let trimmed = original.trim();
        if !trimmed.is_empty() {
            self.display_names
                .insert(norm.to_owned(), trimmed.to_owned());
        }
    }

    /// Returns the nicest known casing for a normalized player name.
    pub fn display_name(&self, norm: &str) -> String {
        self.display_names
            .get(norm)
            .map(|v| v.value().clone())
            .unwrap_or_else(|| norm.to_owned())
    }

    /// Registers an online player's UUID, display name, optional network entity ID, and bypass flag.
    pub fn register_online_player(
        &self,
        uuid: Uuid,
        name: &str,
        network_entity_id: Option<i32>,
        has_bypass: bool,
    ) {
        let key = UuidKey::from(uuid);
        let norm = normalize_name(name);
        self.remember_display_name(&norm, name);
        self.uuid_to_name.insert(key, norm.clone());
        self.name_to_uuid.insert(norm.clone(), key);
        if let Some(eid) = network_entity_id {
            if let Some((_, old_eid)) = self.uuid_to_entity_id.remove(&key) {
                self.entity_id_to_uuid.remove(&old_eid);
            }
            self.entity_id_to_uuid.insert(eid, key);
            self.uuid_to_entity_id.insert(key, eid);
        }
        if has_bypass {
            self.bypassing.insert(key);
        } else {
            self.bypassing.remove(&key);
        }
        self.sync_uuid_mirror_for(key, &norm);
        self.refresh_has_any_uuid_rules();
    }

    /// Updates the cached network entity ID of a player (e.g., on respawn/world change).
    pub fn update_entity_id(&self, uuid: Uuid, entity_id: i32) {
        let key = UuidKey::from(uuid);
        if let Some((_, old_eid)) = self.uuid_to_entity_id.remove(&key) {
            self.entity_id_to_uuid.remove(&old_eid);
        }
        self.entity_id_to_uuid.insert(entity_id, key);
        self.uuid_to_entity_id.insert(key, entity_id);
    }

    /// Unregisters an offline player's runtime session mappings (persisted rules remain intact).
    pub fn unregister_online_player(&self, uuid: Uuid) {
        let key = UuidKey::from(uuid);
        if let Some((_, norm)) = self.uuid_to_name.remove(&key) {
            self.name_to_uuid.remove_if(&norm, |_, v| *v == key);
            self.display_names.remove(&norm);
        }
        if let Some((_, eid)) = self.uuid_to_entity_id.remove(&key) {
            self.entity_id_to_uuid.remove(&eid);
        }
        self.bypassing.remove(&key);
        self.last_reply_target.remove(&key);
        self.last_command_at.remove(&key);
        self.last_combat_at.remove(&key);
    }

    /// Resolves a network entity ID to an online player's UUID in O(1).
    #[inline]
    pub fn uuid_for_entity_id(&self, entity_id: i32) -> Option<Uuid> {
        self.entity_id_to_uuid
            .get(&entity_id)
            .map(|r| Uuid::from(*r.value()))
    }

    /// Resolves an online player's network entity ID in O(1).
    #[inline]
    pub fn entity_id_for_uuid(&self, uuid: Uuid) -> Option<i32> {
        self.uuid_to_entity_id
            .get(&UuidKey::from(uuid))
            .map(|r| *r.value())
    }

    /// Resolves a player's UUID to their normalized name if online.
    #[inline]
    pub fn name_for_uuid(&self, uuid: Uuid) -> Option<String> {
        self.uuid_to_name
            .get(&UuidKey::from(uuid))
            .map(|r| self.display_name(r.value()))
    }

    /// Resolves a player name (case-insensitive) to their online UUID.
    #[inline]
    pub fn uuid_for_name(&self, name: &str) -> Option<Uuid> {
        self.name_to_uuid
            .get(&normalize_name(name))
            .map(|r| Uuid::from(*r.value()))
    }

    /// Returns all currently registered online players as `(Uuid, display_name)`.
    pub fn online_players(&self) -> Vec<(Uuid, String)> {
        self.uuid_to_name
            .iter()
            .map(|e| (Uuid::from(*e.key()), self.display_name(e.value())))
            .collect()
    }

    /// Returns whether `viewer` currently has bypass vision active.
    #[inline]
    pub fn is_bypassing(&self, viewer: Uuid) -> bool {
        self.bypassing.contains(&UuidKey::from(viewer))
    }

    /// Sets bypass vision state for `viewer`.
    pub fn set_bypassing(&self, viewer: Uuid, on: bool) {
        let key = UuidKey::from(viewer);
        if on {
            self.bypassing.insert(key);
        } else {
            self.bypassing.remove(&key);
        }
    }

    /// Toggles bypass vision for `viewer`, returning the new state.
    pub fn toggle_bypass(&self, viewer: Uuid) -> bool {
        let key = UuidKey::from(viewer);
        if self.bypassing.remove(&key).is_some() {
            false
        } else {
            self.bypassing.insert(key);
            true
        }
    }

    /// Core O(1) lock-free asymmetric visibility check by UUID.
    ///
    /// Returns `true` if `viewer` CAN see `target`, `false` if `target` is hidden from `viewer`.
    #[inline]
    pub fn can_see_uuid(&self, viewer: Uuid, target: Uuid) -> bool {
        if !self.is_enabled() {
            return true;
        }
        let v = UuidKey::from(viewer);
        let t = UuidKey::from(target);
        if v == t {
            return true;
        }
        if self.bypassing.contains(&v) {
            return true;
        }
        if self.uuid_blinded.contains(&v) {
            return false;
        }
        if self.uuid_hidden_from_all.contains(&t) {
            return false;
        }
        if let Some(viewers) = self.uuid_hidden_from.get(&t)
            && viewers.contains(&v)
        {
            return false;
        }
        true
    }

    /// Asymmetric visibility check by player names (supports offline players).
    pub fn can_see_name(&self, viewer: &str, target: &str, viewer_has_bypass: bool) -> bool {
        if !self.is_enabled() {
            return true;
        }
        let v = normalize_name(viewer);
        let t = normalize_name(target);
        if v == t {
            return true;
        }
        if viewer_has_bypass {
            return true;
        }
        if self.blinded.contains(&v) {
            return false;
        }
        if self.hidden_from_all.contains(&t) {
            return false;
        }
        if let Some(viewers) = self.hidden_from.get(&t)
            && viewers.contains(&v)
        {
            return false;
        }
        true
    }

    /// Returns `true` if `target` is hidden from at least one player (globally or pairwise).
    pub fn is_hidden_uuid(&self, target: Uuid) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let t = UuidKey::from(target);
        if self.uuid_hidden_from_all.contains(&t) {
            return true;
        }
        if let Some(viewers) = self.uuid_hidden_from.get(&t)
            && !viewers.is_empty()
        {
            return true;
        }
        false
    }

    /// Returns `true` if `target` is hidden from everyone (`all-hidden`).
    pub fn is_hidden_from_all_uuid(&self, target: Uuid) -> bool {
        self.uuid_hidden_from_all.contains(&UuidKey::from(target))
    }

    /// Returns `true` if `target_name` is hidden from everyone (`all-hidden`).
    pub fn is_hidden_from_all_name(&self, target_name: &str) -> bool {
        self.hidden_from_all.contains(&normalize_name(target_name))
    }

    /// Returns `true` if `viewer` is blinded.
    pub fn is_blinded_uuid(&self, viewer: Uuid) -> bool {
        self.uuid_blinded.contains(&UuidKey::from(viewer))
    }

    /// Returns `true` if `viewer_name` is blinded.
    pub fn is_blinded_name(&self, viewer_name: &str) -> bool {
        self.blinded.contains(&normalize_name(viewer_name))
    }

    /// Returns `true` if there is an explicit pairwise hide `(target hidden from viewer)`.
    pub fn has_pair(&self, target: &str, viewer: &str) -> bool {
        let t = normalize_name(target);
        let v = normalize_name(viewer);
        self.hidden_from
            .get(&t)
            .is_some_and(|set| set.contains(&v))
    }

    /// Hides `target` from `viewer` (asymmetric: `viewer` cannot see `target`).
    /// Returns `true` if a new rule was added.
    pub fn hide_pair(&self, target: &str, viewer: &str) -> bool {
        let t = normalize_name(target);
        let v = normalize_name(viewer);
        if t.is_empty() || v.is_empty() || t == v {
            return false;
        }
        self.remember_display_name(&t, target);
        self.remember_display_name(&v, viewer);

        let inserted = self.hidden_from.entry(t.clone()).or_default().insert(v.clone());
        if let (Some(t_id), Some(v_id)) = (
            self.name_to_uuid.get(&t).map(|r| *r.value()),
            self.name_to_uuid.get(&v).map(|r| *r.value()),
        ) {
            self.uuid_hidden_from.entry(t_id).or_default().insert(v_id);
            self.has_any_uuid_rules.store(true, Ordering::Relaxed);
        }
        inserted
    }

    /// Reveals `target` to `viewer` (removes explicit pair). Returns `true` if removed.
    pub fn show_pair(&self, target: &str, viewer: &str) -> bool {
        let t = normalize_name(target);
        let v = normalize_name(viewer);
        let mut removed = false;
        if let Some(set) = self.hidden_from.get(&t) {
            removed = set.remove(&v).is_some();
        }
        self.hidden_from.remove_if(&t, |_, set| set.is_empty());

        if let (Some(t_id), Some(v_id)) = (
            self.name_to_uuid.get(&t).map(|r| *r.value()),
            self.name_to_uuid.get(&v).map(|r| *r.value()),
        ) {
            if let Some(set) = self.uuid_hidden_from.get(&t_id) {
                set.remove(&v_id);
            }
            self.uuid_hidden_from
                .remove_if(&t_id, |_, set| set.is_empty());
            self.refresh_has_any_uuid_rules();
        }
        removed
    }

    /// Hides `target` from ALL players (`all-hidden`). Returns `true` if newly added.
    pub fn hide_from_all(&self, target: &str) -> bool {
        let t = normalize_name(target);
        if t.is_empty() {
            return false;
        }
        self.remember_display_name(&t, target);
        let inserted = self.hidden_from_all.insert(t.clone());
        if let Some(t_id) = self.name_to_uuid.get(&t).map(|r| *r.value()) {
            self.uuid_hidden_from_all.insert(t_id);
            self.has_any_uuid_rules.store(true, Ordering::Relaxed);
        }
        inserted
    }

    /// Reveals `target` to ALL players (removes from `all-hidden` AND clears all outgoing pairs).
    /// Returns `true` if any rule was removed.
    pub fn show_to_all(&self, target: &str) -> bool {
        let t = normalize_name(target);
        let r1 = self.hidden_from_all.remove(&t).is_some();
        let r2 = self.hidden_from.remove(&t).is_some();
        if let Some(t_id) = self.name_to_uuid.get(&t).map(|r| *r.value()) {
            self.uuid_hidden_from_all.remove(&t_id);
            self.uuid_hidden_from.remove(&t_id);
            self.refresh_has_any_uuid_rules();
        }
        r1 || r2
    }

    /// Blinds `viewer` so they cannot see any other player. Returns `true` if newly blinded.
    pub fn blind_player(&self, viewer: &str) -> bool {
        let v = normalize_name(viewer);
        if v.is_empty() {
            return false;
        }
        self.remember_display_name(&v, viewer);
        let inserted = self.blinded.insert(v.clone());
        if let Some(v_id) = self.name_to_uuid.get(&v).map(|r| *r.value()) {
            self.uuid_blinded.insert(v_id);
            self.has_any_uuid_rules.store(true, Ordering::Relaxed);
        }
        inserted
    }

    /// Restores normal vision for a blinded player. Returns `true` if they were blinded.
    pub fn unblind_player(&self, viewer: &str) -> bool {
        let v = normalize_name(viewer);
        let removed = self.blinded.remove(&v).is_some();
        if let Some(v_id) = self.name_to_uuid.get(&v).map(|r| *r.value()) {
            self.uuid_blinded.remove(&v_id);
            self.refresh_has_any_uuid_rules();
        }
        removed
    }

    /// UUID-based direct mutator used by `stealthfilter.v1` FFI `set_hidden`.
    ///
    /// When `viewer_or_all` is [`Uuid::NIL`], sets global stealth (`all-hidden`);
    /// otherwise sets pairwise stealth (`target` hidden from `viewer_or_all`).
    pub fn set_hidden_uuid(&self, target: Uuid, viewer_or_all: Uuid, hidden: bool) -> bool {
        let t_key = UuidKey::from(target);
        let t_name = self
            .uuid_to_name
            .get(&t_key)
            .map(|r| r.value().clone())
            .unwrap_or_else(|| format_uuid_hex(target));

        if viewer_or_all.is_nil() {
            if hidden {
                let changed = self.uuid_hidden_from_all.insert(t_key);
                self.hidden_from_all.insert(t_name);
                self.has_any_uuid_rules.store(true, Ordering::Relaxed);
                changed
            } else {
                let r1 = self.uuid_hidden_from_all.remove(&t_key).is_some();
                let r2 = self.uuid_hidden_from.remove(&t_key).is_some();
                self.hidden_from_all.remove(&t_name);
                self.hidden_from.remove(&t_name);
                self.refresh_has_any_uuid_rules();
                r1 || r2
            }
        } else {
            let v_key = UuidKey::from(viewer_or_all);
            if t_key == v_key {
                return false;
            }
            let v_name = self
                .uuid_to_name
                .get(&v_key)
                .map(|r| r.value().clone())
                .unwrap_or_else(|| format_uuid_hex(viewer_or_all));
            if hidden {
                let changed = self
                    .uuid_hidden_from
                    .entry(t_key)
                    .or_default()
                    .insert(v_key);
                self.hidden_from.entry(t_name).or_default().insert(v_name);
                self.has_any_uuid_rules.store(true, Ordering::Relaxed);
                changed
            } else {
                let mut removed = false;
                if let Some(set) = self.uuid_hidden_from.get(&t_key) {
                    removed = set.remove(&v_key).is_some();
                }
                self.uuid_hidden_from
                    .remove_if(&t_key, |_, set| set.is_empty());
                if let Some(set) = self.hidden_from.get(&t_name) {
                    set.remove(&v_name);
                }
                self.hidden_from.remove_if(&t_name, |_, set| set.is_empty());
                self.refresh_has_any_uuid_rules();
                removed
            }
        }
    }

    /// Clears all pairwise, all-hidden, and blinded rules.
    pub fn clear_all_rules(&self) {
        self.hidden_from.clear();
        self.hidden_from_all.clear();
        self.blinded.clear();
        self.uuid_hidden_from.clear();
        self.uuid_hidden_from_all.clear();
        self.uuid_blinded.clear();
        self.has_any_uuid_rules.store(false, Ordering::Relaxed);
    }

    /// Counts how many viewers `target` is personally hidden from.
    pub fn self_hide_count(&self, target: &str) -> usize {
        let t = normalize_name(target);
        self.hidden_from.get(&t).map_or(0, |s| s.len())
    }

    /// Returns all active pairwise hide rules sorted deterministically.
    pub fn list_pairs(&self) -> Vec<PairRule> {
        let mut out = Vec::new();
        for entry in &self.hidden_from {
            let target = self.display_name(entry.key());
            for viewer in entry.value().iter() {
                out.push(PairRule {
                    target: target.clone(),
                    viewer: self.display_name(viewer.key()),
                });
            }
        }
        out.sort_by(|a, b| a.target.cmp(&b.target).then(a.viewer.cmp(&b.viewer)));
        out
    }

    /// Returns all globally hidden player names sorted deterministically.
    pub fn list_all_hidden(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .hidden_from_all
            .iter()
            .map(|e| self.display_name(e.key()))
            .collect();
        out.sort();
        out
    }

    /// Returns all blinded player names sorted deterministically.
    pub fn list_blinded(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .blinded
            .iter()
            .map(|e| self.display_name(e.key()))
            .collect();
        out.sort();
        out
    }

    /// Returns all unique known player names (online + referenced in rules).
    pub fn all_known_names(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for e in &self.display_names {
            set.insert(e.value().clone());
        }
        for e in &self.uuid_to_name {
            set.insert(self.display_name(e.value()));
        }
        set.into_iter().collect()
    }

    /// Returns all viewers currently unable to see `target` (by explicit pair).
    pub fn viewers_hidden_from_target(&self, target: &str) -> Vec<String> {
        let t = normalize_name(target);
        let mut out = Vec::new();
        if let Some(set) = self.hidden_from.get(&t) {
            for v in set.iter() {
                out.push(self.display_name(v.key()));
            }
        }
        out.sort();
        out
    }

    /// Returns all targets currently hidden from `viewer` (by explicit pair or global stealth).
    pub fn targets_hidden_from_viewer(&self, viewer: &str) -> Vec<String> {
        let v = normalize_name(viewer);
        let mut set = BTreeSet::new();
        for entry in &self.hidden_from {
            if entry.value().contains(&v) {
                set.insert(self.display_name(entry.key()));
            }
        }
        for t in self.hidden_from_all.iter() {
            if t.key() != &v {
                set.insert(self.display_name(t.key()));
            }
        }
        set.into_iter().collect()
    }

    /// Records a PvP combat event for combat-tag enforcement.
    pub fn tag_combat(&self, player: Uuid) {
        self.last_combat_at
            .insert(UuidKey::from(player), Instant::now());
    }

    /// Checks personal anti-abuse constraints (cooldown, combat tag, max self-hides).
    pub fn check_personal_hide_abuse(
        &self,
        player: Uuid,
        player_name: &str,
        cfg: &StealthConfig,
        adding_new_hide: bool,
    ) -> AbuseCheck {
        let key = UuidKey::from(player);
        let now = Instant::now();

        if cfg.personal.combat_tag_seconds > 0
            && adding_new_hide
            && let Some(tagged) = self.last_combat_at.get(&key)
        {
            let window = Duration::from_secs(cfg.personal.combat_tag_seconds);
            if let Some(rem) = window.checked_sub(now.saturating_duration_since(*tagged))
                && !rem.is_zero()
            {
                return AbuseCheck::CombatTagged(rem.as_secs().max(1));
            }
        }

        if cfg.personal.command_cooldown_seconds > 0
            && let Some(last) = self.last_command_at.get(&key)
        {
            let window = Duration::from_secs(cfg.personal.command_cooldown_seconds);
            if let Some(rem) = window.checked_sub(now.saturating_duration_since(*last))
                && !rem.is_zero()
            {
                return AbuseCheck::Cooldown(rem.as_secs().max(1));
            }
        }

        if adding_new_hide
            && cfg.personal.max_self_hides > 0
            && self.self_hide_count(player_name) >= cfg.personal.max_self_hides
        {
            return AbuseCheck::MaxSelfHidesReached(cfg.personal.max_self_hides);
        }

        AbuseCheck::Allowed
    }

    /// Stamps the player's last personal stealth command time for cooldown tracking.
    pub fn stamp_personal_command(&self, player: Uuid) {
        self.last_command_at
            .insert(UuidKey::from(player), Instant::now());
    }

    /// Records the last whisper target for `/r` reply interception.
    pub fn record_reply_partner(&self, player: Uuid, partner_name: &str) {
        self.last_reply_target
            .insert(UuidKey::from(player), normalize_name(partner_name));
    }

    /// Evaluates whether a command executed by `executor` leaks or targets a hidden player.
    pub fn evaluate_command_interception(
        &self,
        executor_uuid: Uuid,
        executor_name: &str,
        executor_has_bypass: bool,
        raw_command: &str,
        cfg: &InterceptedCommandsConfig,
    ) -> CommandInterception {
        if !self.is_enabled() || executor_has_bypass || self.is_bypassing(executor_uuid) {
            return CommandInterception::Allow;
        }
        let trimmed = raw_command.trim().trim_start_matches('/');
        if trimmed.is_empty() {
            return CommandInterception::Allow;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        if tokens.is_empty() {
            return CommandInterception::Allow;
        }

        // Strip namespace prefix (`essentials:msg` -> `msg`) and optional `cmi` wrapper.
        let mut idx = 0usize;
        let first = strip_namespace(tokens[0]);
        if first.eq_ignore_ascii_case("cmi") && tokens.len() > 1 {
            idx = 1;
        }
        let cmd = strip_namespace(tokens[idx]).to_ascii_lowercase();
        let args = &tokens[idx + 1..];

        // 1. Reply commands (`/r`, `/reply`, `/er`, `/ereply`).
        if cfg.reply.iter().any(|r| r.eq_ignore_ascii_case(&cmd)) {
            if let Some(partner) = self.last_reply_target.get(&UuidKey::from(executor_uuid))
                && !self.can_see_name(executor_name, partner.value(), false)
            {
                return CommandInterception::Block {
                    hidden_target: self.display_name(partner.value()),
                };
            }
            return CommandInterception::Allow;
        }

        // 2. Subcommand-based targets (`mail send <player>`, `eco pay <player>`, ...).
        if args.len() >= 2 {
            let pair_cmd = format!("{} {}", cmd, args[0].to_ascii_lowercase());
            if cfg
                .subcommand_target
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&pair_cmd))
            {
                let target = args[1];
                if !self.can_see_name(executor_name, target, false) {
                    return CommandInterception::Block {
                        hidden_target: target.to_owned(),
                    };
                }
                return CommandInterception::Allow;
            }
        }

        // 3. Dual-target commands (`tp <p1> <p2>`, `tp2p <p1> <p2>`).
        if args.len() >= 2
            && cfg
                .dual_target
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&cmd))
        {
            for &candidate in &args[..2] {
                if !self.can_see_name(executor_name, candidate, false) {
                    return CommandInterception::Block {
                        hidden_target: candidate.to_owned(),
                    };
                }
            }
            return CommandInterception::Allow;
        }

        // 4. Single-target commands (`msg <target> ...`, `tpa <target>`, `pay <target> ...`).
        if !args.is_empty()
            && cfg
                .single_target
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&cmd))
        {
            let target = args[0];
            if !self.can_see_name(executor_name, target, false) {
                return CommandInterception::Block {
                    hidden_target: target.to_owned(),
                };
            }
            // Track whisper reply partner if this is a messaging command.
            if matches!(
                cmd.as_str(),
                "msg" | "tell" | "whisper" | "w" | "m" | "pm" | "dm" | "message" | "emsg" | "etell"
            ) {
                self.record_reply_partner(executor_uuid, target);
                if let Some(target_uuid) = self.uuid_for_name(target) {
                    self.record_reply_partner(target_uuid, executor_name);
                }
            }
        }

        CommandInterception::Allow
    }

    /// Applies native Soulshale visibility (`PlayerView::hide_entity`/`show_entity` + tablist)
    /// for a single `(viewer, target)` pair on `viewer`'s owner `ctx`.
    pub fn sync_pair_on_viewer_ctx(&self, ctx: &Ctx<'_>, viewer: Uuid, target: Uuid) {
        if viewer.to_u128() == target.to_u128() {
            return;
        }
        let visible = self.can_see_uuid(viewer, target);
        let view = PlayerView::of(viewer);
        if visible {
            let _ = view.show_entity(ctx, target);
            let _ = view.list_player(target, true);
        } else {
            let _ = view.hide_entity(ctx, target);
            let _ = view.list_player(target, false);
            if let Some(eid) = self.entity_id_for_uuid(target) {
                let _ = packets::remove_entities(&[eid]).send(viewer);
            }
            let _ = packets::player_info_remove(&[target]).send(viewer);
        }
    }

    /// Synchronizes all online targets for a single `viewer` on `viewer`'s owner `ctx`.
    pub fn sync_viewer_on_ctx(&self, ctx: &Ctx<'_>, viewer: Uuid) {
        let online: Vec<Uuid> = self.uuid_to_name.iter().map(|e| Uuid::from(*e.key())).collect();
        for target in online {
            if target.to_u128() != viewer.to_u128() {
                self.sync_pair_on_viewer_ctx(ctx, viewer, target);
            }
        }
    }

    /// Schedules full bidirectional visibility sync across all online players via Soulshale's
    /// entity-owner scheduler (zero main-thread blocking, region-safe).
    pub fn schedule_sync_all(self: &std::sync::Arc<Self>, delay_ticks: u64) {
        let online: Vec<Uuid> = self.uuid_to_name.iter().map(|e| Uuid::from(*e.key())).collect();
        for viewer in online {
            let matrix = std::sync::Arc::clone(self);
            let _ = scheduler::run_on(Owner::of_entity(viewer), delay_ticks, move |ctx| {
                matrix.sync_viewer_on_ctx(ctx, viewer);
                Ok(())
            });
        }
    }

    /// Schedules visibility sync for one player (both what `player` sees and how others see `player`).
    pub fn schedule_sync_player(self: &std::sync::Arc<Self>, player: Uuid, delay_ticks: u64) {
        // 1. Update what `player` sees on `player`'s owner.
        {
            let matrix = std::sync::Arc::clone(self);
            let _ = scheduler::run_on(Owner::of_entity(player), delay_ticks, move |ctx| {
                matrix.sync_viewer_on_ctx(ctx, player);
                Ok(())
            });
        }
        // 2. Update how every other online player sees `player` on each viewer's owner.
        let others: Vec<Uuid> = self
            .uuid_to_name
            .iter()
            .map(|e| Uuid::from(*e.key()))
            .filter(|u| u.to_u128() != player.to_u128())
            .collect();
        for viewer in others {
            let matrix = std::sync::Arc::clone(self);
            let _ = scheduler::run_on(Owner::of_entity(viewer), delay_ticks, move |ctx| {
                matrix.sync_pair_on_viewer_ctx(ctx, viewer, player);
                Ok(())
            });
        }
    }

    fn rebuild_uuid_mirrors(&self) {
        self.uuid_hidden_from.clear();
        self.uuid_hidden_from_all.clear();
        self.uuid_blinded.clear();
        let pairs: Vec<(UuidKey, String)> = self
            .uuid_to_name
            .iter()
            .map(|e| (*e.key(), e.value().clone()))
            .collect();
        for (key, norm) in pairs {
            self.sync_uuid_mirror_for(key, &norm);
        }
    }

    fn sync_uuid_mirror_for(&self, key: UuidKey, norm: &str) {
        if self.hidden_from_all.contains(norm) {
            self.uuid_hidden_from_all.insert(key);
        } else {
            self.uuid_hidden_from_all.remove(&key);
        }
        if self.blinded.contains(norm) {
            self.uuid_blinded.insert(key);
        } else {
            self.uuid_blinded.remove(&key);
        }
        // Outgoing: `norm` hidden from viewers.
        if let Some(viewers) = self.hidden_from.get(norm) {
            let set = self.uuid_hidden_from.entry(key).or_default();
            for v_name in viewers.iter() {
                if let Some(v_id) = self.name_to_uuid.get(v_name.key()) {
                    set.insert(*v_id.value());
                }
            }
        }
        // Incoming: other targets hidden from `norm`.
        for entry in &self.hidden_from {
            if entry.value().contains(norm)
                && let Some(t_id) = self.name_to_uuid.get(entry.key())
            {
                self.uuid_hidden_from
                    .entry(*t_id.value())
                    .or_default()
                    .insert(key);
            }
        }
        self.refresh_has_any_uuid_rules();
    }
}

fn strip_namespace(token: &str) -> &str {
    token.rsplit_once(':').map_or(token, |(_, rhs)| rhs)
}

fn format_uuid_hex(u: Uuid) -> String {
    format!("{:016x}{:016x}", u.hi, u.lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 1, lo: n }
    }

    #[test]
    fn asymmetric_visibility_matrix_pair_all_blind_and_bypass() {
        let m = StealthMatrix::new(true);
        let ntt = uid(1);
        let betu = uid(2);
        let carol = uid(3);
        let admin = uid(4);

        m.register_online_player(ntt, "NTTQUIEEN", Some(101), false);
        m.register_online_player(betu, "+Betu_Sama", Some(102), false);
        m.register_online_player(carol, "Carol", Some(103), false);
        m.register_online_player(admin, "Admin", Some(104), true);

        // Initially everyone sees everyone.
        assert!(m.can_see_uuid(betu, ntt));
        assert!(m.can_see_uuid(ntt, betu));

        // Pairwise asymmetric hide: NTTQUIEEN hidden from +Betu_Sama.
        assert!(m.hide_pair("NTTQUIEEN", "+Betu_Sama"));
        assert!(!m.can_see_uuid(betu, ntt));
        assert!(m.can_see_uuid(ntt, betu)); // asymmetric!
        assert!(m.can_see_uuid(carol, ntt)); // carol still sees ntt
        assert!(m.can_see_uuid(admin, ntt)); // admin bypasses
        assert!(m.is_hidden_uuid(ntt));
        assert!(!m.is_hidden_uuid(betu));

        // Self is always visible.
        assert!(m.can_see_uuid(ntt, ntt));

        // Global stealth: Carol hidden from ALL.
        assert!(m.hide_from_all("Carol"));
        assert!(!m.can_see_uuid(ntt, carol));
        assert!(!m.can_see_uuid(betu, carol));
        assert!(m.can_see_uuid(admin, carol)); // admin bypasses
        assert!(m.can_see_uuid(carol, carol)); // self visible

        // Toggle admin bypass off -> admin can no longer see Carol.
        assert!(!m.toggle_bypass(admin));
        assert!(!m.can_see_uuid(admin, carol));
        assert!(m.toggle_bypass(admin));
        assert!(m.can_see_uuid(admin, carol));

        // Blind viewer: +Betu_Sama blinded -> sees nobody except self.
        assert!(m.blind_player("+Betu_Sama"));
        assert!(!m.can_see_uuid(betu, ntt));
        assert!(!m.can_see_uuid(betu, admin));
        assert!(m.can_see_uuid(betu, betu));
        assert!(m.unblind_player("+Betu_Sama"));
        assert!(m.can_see_uuid(betu, admin));
        assert!(!m.can_see_uuid(betu, ntt)); // explicit pair still active

        // Master disable makes everyone visible.
        m.set_enabled(false);
        assert!(m.can_see_uuid(betu, ntt));
        assert!(m.can_see_uuid(ntt, carol));
        m.set_enabled(true);

        // Reveal pair & reveal all.
        assert!(m.show_pair("NTTQUIEEN", "+Betu_Sama"));
        assert!(m.can_see_uuid(betu, ntt));
        assert!(m.show_to_all("Carol"));
        assert!(m.can_see_uuid(ntt, carol));
    }

    #[test]
    fn command_interception_blocks_cmi_single_dual_subcommand_and_reply() {
        let m = StealthMatrix::new(true);
        let ntt = uid(1);
        let betu = uid(2);
        let carol = uid(3);
        m.register_online_player(ntt, "NTTQUIEEN", Some(10), false);
        m.register_online_player(betu, "+Betu_Sama", Some(11), false);
        m.register_online_player(carol, "Carol", Some(12), false);
        m.hide_pair("NTTQUIEEN", "+Betu_Sama");

        let cfg = InterceptedCommandsConfig::default();

        // Single-target & CMI-prefixed commands blocked for +Betu_Sama targeting NTTQUIEEN.
        assert_eq!(
            m.evaluate_command_interception(betu, "+Betu_Sama", false, "/msg NTTQUIEEN hi", &cfg),
            CommandInterception::Block {
                hidden_target: "NTTQUIEEN".to_owned()
            }
        );
        assert_eq!(
            m.evaluate_command_interception(
                betu,
                "+Betu_Sama",
                false,
                "/cmi tpa nttquieen",
                &cfg
            ),
            CommandInterception::Block {
                hidden_target: "nttquieen".to_owned()
            }
        );
        // Subcommand-based (`mail send`).
        assert_eq!(
            m.evaluate_command_interception(
                betu,
                "+Betu_Sama",
                false,
                "/mail send NTTQUIEEN hello",
                &cfg
            ),
            CommandInterception::Block {
                hidden_target: "NTTQUIEEN".to_owned()
            }
        );
        // Dual-target (`tp2p`).
        assert_eq!(
            m.evaluate_command_interception(
                betu,
                "+Betu_Sama",
                false,
                "/tp2p Carol NTTQUIEEN",
                &cfg
            ),
            CommandInterception::Block {
                hidden_target: "NTTQUIEEN".to_owned()
            }
        );
        // Reply command (`/r`) when last partner is hidden.
        m.record_reply_partner(betu, "NTTQUIEEN");
        assert_eq!(
            m.evaluate_command_interception(betu, "+Betu_Sama", false, "/r hey", &cfg),
            CommandInterception::Block {
                hidden_target: "NTTQUIEEN".to_owned()
            }
        );
        // Asymmetric: NTTQUIEEN CAN still message +Betu_Sama.
        assert_eq!(
            m.evaluate_command_interception(ntt, "NTTQUIEEN", false, "/msg +Betu_Sama hi", &cfg),
            CommandInterception::Allow
        );
        // Bypass admin can always execute.
        assert_eq!(
            m.evaluate_command_interception(betu, "+Betu_Sama", true, "/msg NTTQUIEEN hi", &cfg),
            CommandInterception::Allow
        );
    }

    #[test]
    fn personal_anti_abuse_enforces_combat_tag_cooldown_and_max_self_hides() {
        let m = StealthMatrix::new(true);
        let me = uid(50);
        m.register_online_player(me, "PlayerOne", Some(50), false);
        let mut cfg = StealthConfig::default();
        cfg.personal.max_self_hides = 2;
        cfg.personal.command_cooldown_seconds = 5;
        cfg.personal.combat_tag_seconds = 10;

        assert_eq!(
            m.check_personal_hide_abuse(me, "PlayerOne", &cfg, true),
            AbuseCheck::Allowed
        );

        // Combat tag blocks new hides.
        m.tag_combat(me);
        assert!(matches!(
            m.check_personal_hide_abuse(me, "PlayerOne", &cfg, true),
            AbuseCheck::CombatTagged(_)
        ));
        // Showing while combat-tagged is still allowed when not on cooldown.
        assert_eq!(
            m.check_personal_hide_abuse(me, "PlayerOne", &cfg, false),
            AbuseCheck::Allowed
        );

        // Cooldown blocks toggles.
        m.stamp_personal_command(me);
        assert!(matches!(
            m.check_personal_hide_abuse(me, "PlayerOne", &cfg, false),
            AbuseCheck::Cooldown(_)
        ));

        // Max self-hides enforcement when timers disabled.
        cfg.personal.command_cooldown_seconds = 0;
        cfg.personal.combat_tag_seconds = 0;
        m.hide_pair("PlayerOne", "Bob");
        m.hide_pair("PlayerOne", "Carol");
        assert_eq!(
            m.check_personal_hide_abuse(me, "PlayerOne", &cfg, true),
            AbuseCheck::MaxSelfHidesReached(2)
        );
    }

    #[test]
    fn matrix_load_and_export_round_trip_matches_stealthguard_data_schema() {
        let mut vis = VisibilityData::default();
        vis.pairs
            .insert("NTTQUIEEN".to_owned(), vec!["+Betu_Sama".to_owned()]);
        vis.all_hidden.push("ShadowMod".to_owned());
        vis.blind.push("BlindTester".to_owned());

        let m = StealthMatrix::new(true);
        m.load_from_data(&vis);
        assert!(!m.can_see_name("+betu_sama", "nttquieen", false));
        assert!(m.can_see_name("nttquieen", "+betu_sama", false));
        assert!(!m.can_see_name("Anyone", "ShadowMod", false));
        assert!(!m.can_see_name("BlindTester", "Anyone", false));

        let exported = m.export_data();
        assert_eq!(exported, vis);
    }
}
