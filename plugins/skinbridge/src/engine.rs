//! Central concurrent engine coordinating configuration, SQLite WAL storage,
//! in-memory active skin snapshots, non-blocking async skin fetches, and native
//! Soulshale player profile updates (`set_profile` + `refresh`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;
use rand::Rng as _;
use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;

use crate::config::{SkinBridgeConfig, sibling_skinsrestorer_dir};
use crate::fetcher::{SkinFetcher, fetch_mineskin_url, fetch_mojang_skin};
use crate::migrate::{self, ImportReport};
use crate::model::{
    DecodedTexture, PlayerSkinRecord, RecommendedSkin, SkinData, SkinType, SkinVariant,
    decode_texture_value, extract_textures_from_properties_json, format_abi_uuid, is_skin_url,
    make_skin_key, now_epoch_secs, parse_abi_uuid,
};
use crate::storage::{SkinStorage, StorageStats};

/// Active in-memory skin snapshot for fast lock-free placeholder & FFI lookups.
#[derive(Clone, Debug)]
pub struct ActiveSkin {
    /// Display name / identifier of the active skin.
    pub skin_name: String,
    /// Skin source category.
    pub skin_type: SkinType,
    /// Base64 textures value.
    pub value: String,
    /// Mojang RSA signature.
    pub signature: String,
    /// Pre-decoded texture metadata (URL, hash ID, arm model).
    pub decoded: Option<DecodedTexture>,
}

impl ActiveSkin {
    /// Builds an [`ActiveSkin`] from a [`SkinData`] record.
    pub fn from_skin_data(skin: &SkinData) -> Self {
        Self {
            skin_name: skin.display_name.clone(),
            skin_type: skin.skin_type,
            value: skin.value.clone(),
            signature: skin.signature.clone(),
            decoded: decode_texture_value(&skin.value),
        }
    }

    /// Builds an [`ActiveSkin`] from raw name + `(value, signature)`.
    pub fn from_raw(skin_name: String, skin_type: SkinType, value: String, signature: String) -> Self {
        let decoded = decode_texture_value(&value);
        Self {
            skin_name,
            skin_type,
            value,
            signature,
            decoded,
        }
    }
}

/// Core thread-safe skin engine shared across event handlers, commands, placeholders, and FFI.
#[derive(Debug)]
pub struct SkinEngine {
    data_dir: PathBuf,
    config: RwLock<SkinBridgeConfig>,
    storage: Arc<SkinStorage>,
    fetcher: SkinFetcher,
    /// Active applied/assigned skin per canonical lowercase UUID string.
    active_skins: DashMap<String, ActiveSkin>,
    /// Currently online player names per canonical lowercase UUID string.
    online_names: DashMap<String, String>,
    /// Original join-time `profile_properties` JSON captured before SkinBridge overrides it.
    original_properties: DashMap<String, String>,
    /// Loaded recommended skins from `../SkinsRestorer/recommendations.json`.
    recommendations: RwLock<Vec<RecommendedSkin>>,
}

impl SkinEngine {
    /// Opens SQLite WAL storage at `data_dir/skinbridge.db`, loads `../SkinsRestorer/config.yml`
    /// (falling back to `data_dir/config.yml`), imports existing SkinsRestorer data, and starts
    /// the background Tokio fetcher runtime.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir)
            .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;
        let cfg = SkinBridgeConfig::load_for_data_dir(data_dir);
        let db_path = data_dir.join("skinbridge.db");
        let storage = Arc::new(SkinStorage::open(&db_path)?);
        let fetcher = SkinFetcher::new(cfg.api_timeout_secs)?;

        let sr_dir = sibling_skinsrestorer_dir(data_dir);
        let recs = if sr_dir.is_dir() {
            let fp = migrate::compute_sr_dir_fingerprint(&sr_dir);
            let stored_fp = storage
                .get_meta("sr_import_fingerprint")
                .ok()
                .flatten();
            let stats = storage.stats().unwrap_or_default();
            let needs_import =
                stored_fp.as_deref() != Some(fp.as_str()) || (stats.players == 0 && stats.skins == 0);
            if needs_import {
                let (report, recs) = migrate::import_from_skinsrestorer_dir(
                    &sr_dir,
                    &storage,
                    cfg.max_history_length,
                )
                .unwrap_or_default();
                let _ = storage.set_meta("sr_import_fingerprint", &fp);
                if report.players_imported > 0
                    || report.skins_imported > 0
                    || report.uuid_cache_imported > 0
                    || report.recommendations_loaded > 0
                {
                    soulshale_plugin::info!(
                        "skinbridge: imported from {} ({} players, {} skins, {} uuid_cache, {} recommendations)",
                        sr_dir.display(),
                        report.players_imported,
                        report.skins_imported,
                        report.uuid_cache_imported,
                        report.recommendations_loaded,
                    );
                }
                recs
            } else {
                let recs =
                    migrate::load_recommendations(&sr_dir.join("recommendations.json")).unwrap_or_default();
                soulshale_plugin::info!(
                    "skinbridge: skipped re-import (unchanged fingerprint; {} players, {} skins, {} recommendations cached)",
                    stats.players,
                    stats.skins,
                    recs.len()
                );
                recs
            }
        } else {
            Vec::new()
        };

        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            config: RwLock::new(cfg),
            storage,
            fetcher,
            active_skins: DashMap::new(),
            online_names: DashMap::new(),
            original_properties: DashMap::new(),
            recommendations: RwLock::new(recs),
        })
    }

    /// Returns a cloned snapshot of the active configuration.
    pub fn config(&self) -> SkinBridgeConfig {
        self.config.read().clone()
    }

    /// inspired by the in-memory configuration (useful in tests or programmatic reload).
    pub fn set_config(&self, cfg: SkinBridgeConfig) {
        *self.config.write() = cfg;
    }

    /// Reloads `config.yml` and `recommendations.json` from disk.
    pub fn reload(&self) -> SkinBridgeConfig {
        let cfg = SkinBridgeConfig::load_for_data_dir(&self.data_dir);
        let sr_dir = sibling_skinsrestorer_dir(&self.data_dir);
        if let Ok(recs) = migrate::load_recommendations(&sr_dir.join("recommendations.json"))
            && !recs.is_empty()
        {
            *self.recommendations.write() = recs;
        }
        *self.config.write() = cfg.clone();
        cfg
    }

    /// Runs an explicit SkinsRestorer directory import (`/sr import`).
    pub fn import_skinsrestorer(&self) -> Result<ImportReport, String> {
        let cfg = self.config();
        let sr_dir = sibling_skinsrestorer_dir(&self.data_dir);
        let (report, recs) =
            migrate::import_from_skinsrestorer_dir(&sr_dir, &self.storage, cfg.max_history_length)?;
        if sr_dir.is_dir() {
            let fp = migrate::compute_sr_dir_fingerprint(&sr_dir);
            let _ = self.storage.set_meta("sr_import_fingerprint", &fp);
        }
        if !recs.is_empty() {
            *self.recommendations.write() = recs;
        }
        Ok(report)
    }

    /// Access to underlying SQLite WAL storage.
    pub fn storage(&self) -> &SkinStorage {
        &self.storage
    }

    /// Returns storage counts + recommended skins count.
    pub fn status_counts(&self) -> Result<(StorageStats, usize), String> {
        let stats = self.storage.stats()?;
        let rec_count = self.recommendations.read().len();
        Ok((stats, rec_count))
    }

    /// Shuts down the dedicated background Tokio runtime cleanly.
    pub fn shutdown(&self) {
        self.fetcher.shutdown();
    }

    /// Returns the player's currently active skin from memory, or resolves from SQLite if stored.
    pub fn get_active_skin(&self, player: AbiUuid) -> Option<ActiveSkin> {
        let uuid_str = format_abi_uuid(player);
        if let Some(entry) = self.active_skins.get(&uuid_str) {
            return Some(entry.value().clone());
        }
        let rec = self.storage.get_player_skin(&uuid_str).ok().flatten()?;
        let skin = self.resolve_stored_record_sync(&rec)?;
        let active = ActiveSkin::from_skin_data(&skin);
        self.active_skins.insert(uuid_str, active.clone());
        Some(active)
    }

    /// Returns the player's assigned skin name (without requiring the texture to be loaded yet).
    pub fn get_assigned_skin_name(&self, player: AbiUuid) -> Option<String> {
        let uuid_str = format_abi_uuid(player);
        if let Some(entry) = self.active_skins.get(&uuid_str) {
            return Some(entry.skin_name.clone());
        }
        self.storage
            .get_player_skin(&uuid_str)
            .ok()
            .flatten()
            .map(|r| r.skin_identifier)
    }

    /// Looks up a player's last known username (online cache first, then SQLite).
    pub fn get_player_name(&self, player: AbiUuid) -> Option<String> {
        let uuid_str = format_abi_uuid(player);
        if let Some(name) = self.online_names.get(&uuid_str) {
            return Some(name.value().clone());
        }
        if let Ok(name) = Player::new(player).name() {
            return Some(name);
        }
        self.storage
            .get_player_skin(&uuid_str)
            .ok()
            .flatten()
            .map(|r| r.last_known_name)
            .filter(|n| !n.is_empty())
    }

    /// Returns a cloned list of loaded recommendations.
    pub fn recommendations(&self) -> Vec<RecommendedSkin> {
        self.recommendations.read().clone()
    }

    /// Picks a random skin from loaded recommendations (or cached skins in SQLite as fallback),
    /// skipping entries blocked by `commands.disabledSkins`.
    pub fn pick_random_skin(&self) -> Option<SkinData> {
        let cfg = self.config();
        if cfg.fetch_recommended_skins {
            let recs = self.recommendations.read();
            let allowed: Vec<&RecommendedSkin> = recs
                .iter()
                .filter(|r| !cfg.is_skin_disabled(&r.skin_id) && !cfg.is_skin_disabled(&r.skin_name))
                .collect();
            if !allowed.is_empty() {
                let idx = rand::rng().random_range(0..allowed.len());
                if let Some(r) = allowed.get(idx) {
                    return Some(recommended_to_skin_data(r));
                }
            }
        }
        let stored: Vec<SkinData> = self
            .storage
            .search_skins("", 128)
            .ok()?
            .into_iter()
            .filter(|s| !cfg.is_skin_disabled(&s.display_name))
            .collect();
        if stored.is_empty() {
            return None;
        }
        let idx = rand::rng().random_range(0..stored.len());
        stored.into_iter().nth(idx)
    }

    /// Searches both SQLite stored skins and loaded recommendations for `query`.
    pub fn search_skins(&self, query: &str, limit: usize) -> Vec<SkinData> {
        let needle = query.trim().to_ascii_lowercase();
        let mut out = self.storage.search_skins(&needle, limit).unwrap_or_default();
        if out.len() < limit {
            let recs = self.recommendations.read();
            for r in recs.iter() {
                if out.len() >= limit {
                    break;
                }
                if needle.is_empty()
                    || r.skin_name.to_ascii_lowercase().contains(&needle)
                    || r.skin_id.to_ascii_lowercase().contains(&needle)
                {
                    let data = recommended_to_skin_data(r);
                    if !out.iter().any(|s| s.skin_key == data.skin_key) {
                        out.push(data);
                    }
                }
            }
        }
        out
    }

    /// Checks whether a player is currently on cooldown for `group_name` (e.g. `"skin"`).
    /// Returns remaining seconds (`0` if clear).
    pub fn check_cooldown(&self, player: AbiUuid, group_name: &str) -> u64 {
        let uuid_str = format_abi_uuid(player);
        self.storage
            .remaining_cooldown(&uuid_str, group_name, now_epoch_secs())
            .unwrap_or(0)
    }

    /// Records a cooldown of `duration_secs` seconds for `(player, group_name)`.
    pub fn apply_cooldown(&self, player: AbiUuid, group_name: &str, duration_secs: u64) {
        if duration_secs == 0 {
            return;
        }
        let uuid_str = format_abi_uuid(player);
        let expires = now_epoch_secs().saturating_add(duration_secs as i64);
        if let Err(e) = self.storage.set_cooldown(&uuid_str, group_name, expires) {
            soulshale_plugin::warn!("skinbridge: failed to persist cooldown for {uuid_str}: {e}");
        }
    }

    /// Handles `PlayerJoin`: caches name & original properties, then applies stored/default/own skin
    /// without blocking the Soulshale tick thread.
    pub fn on_player_join(self: &Arc<Self>, ctx: &Ctx<'_>, player: AbiUuid, name: &str) {
        let uuid_str = format_abi_uuid(player);
        self.online_names.insert(uuid_str.clone(), name.to_owned());
        let _ = self.storage.update_player_name(&uuid_str, name);

        // Snapshot original join-time profile properties (so `/skin clear` can restore cleanly).
        let orig_props = soulshale_plugin::raw::players::profile_properties(player)
            .unwrap_or_else(|_| "[]".to_owned());
        let has_native_skin = extract_textures_from_properties_json(&orig_props).is_some();
        self.original_properties.insert(uuid_str.clone(), orig_props);

        let cfg = self.config();
        if cfg.disable_on_join_skins {
            return;
        }

        // 1. Explicit stored assignment for this player?
        if let Ok(Some(rec)) = self.storage.get_player_skin(&uuid_str) {
            if let Some(fresh) = self.resolve_fresh_record_sync(&rec, &cfg) {
                self.apply_immediately_in_ctx(ctx, player, name, &fresh, false);
                return;
            }
            // Apply stale cached texture right away if available, then refresh async in background.
            if let Some(stale) = self.resolve_stored_record_sync(&rec) {
                self.apply_immediately_in_ctx(ctx, player, name, &stale, false);
                if cfg.disallow_auto_update_skin || rec.skin_type != SkinType::Player {
                    return;
                }
            }
            self.spawn_resolve_and_apply(
                player,
                name.to_owned(),
                rec.skin_type,
                rec.skin_identifier,
                rec.skin_variant,
                false,
                true,
                None,
            );
            return;
        }

        // 2. Default skin when enabled?
        if let Some(default_entry) = cfg.pick_default_skin(has_native_skin) {
            if default_entry.eq_ignore_ascii_case("<random>") {
                if let Some(rand_skin) = self.pick_random_skin() {
                    self.apply_immediately_in_ctx(ctx, player, name, &rand_skin, false);
                }
                return;
            }
            if let Some(cached) = self.resolve_name_fresh_sync(&default_entry, &cfg) {
                self.apply_immediately_in_ctx(ctx, player, name, &cached, false);
                return;
            }
            let kind = if is_skin_url(&default_entry) {
                SkinType::Url
            } else {
                SkinType::Player
            };
            self.spawn_resolve_and_apply(
                player,
                name.to_owned(),
                kind,
                default_entry,
                None,
                false,
                false,
                None,
            );
            return;
        }

        // 3. Offline/cracked player without native textures: restore skin matching their own username.
        if !has_native_skin || cfg.always_apply_premium {
            if let Some(cached) = self.resolve_name_fresh_sync(name, &cfg) {
                self.apply_immediately_in_ctx(ctx, player, name, &cached, false);
                return;
            }
            if !cfg.no_connections {
                self.spawn_resolve_and_apply(
                    player,
                    name.to_owned(),
                    SkinType::Player,
                    name.to_owned(),
                    None,
                    false,
                    false,
                    None,
                );
            }
        }
    }

    /// Handles `PlayerLeave`: removes transient online tracking while preserving SQLite persistence.
    pub fn on_player_leave(&self, player: AbiUuid) {
        let uuid_str = format_abi_uuid(player);
        self.online_names.remove(&uuid_str);
        self.original_properties.remove(&uuid_str);
        self.active_skins.remove(&uuid_str);
    }

    /// Handles `PlayerResourcePack`: reapplies active skin when `server.resourcePackFix` is enabled.
    pub fn on_resource_pack_event(&self, ctx: &Ctx<'_>, player: AbiUuid) {
        let cfg = self.config();
        if !cfg.resource_pack_fix {
            return;
        }
        let uuid_str = format_abi_uuid(player);
        let Some(active) = self.active_skins.get(&uuid_str).map(|e| e.value().clone()) else {
            return;
        };
        let name = self
            .online_names
            .get(&uuid_str)
            .map(|e| e.value().clone())
            .or_else(|| Player::new(player).name().ok())
            .unwrap_or_default();
        if name.is_empty() {
            return;
        }
        let props_json = crate::model::encode_profile_properties(&active.value, &active.signature);
        let _ = soulshale_plugin::raw::players::set_profile(ctx, player, &name, &props_json);
    }

    /// Assigns a skin by name or URL for a target player (online or offline).
    ///
    /// Persists the assignment, pushes previous skin to history, and applies immediately if cached
    /// or spawns an async Mojang/MineSkin fetch if not cached (or `force_refresh` is true).
    #[allow(clippy::too_many_arguments)]
    pub fn assign_skin(
        self: &Arc<Self>,
        target_uuid: AbiUuid,
        target_name: String,
        identifier: String,
        variant: Option<SkinVariant>,
        force_refresh: bool,
        notify_player: Option<AbiUuid>,
    ) -> Result<String, String> {
        self.assign_skin_with_type(
            target_uuid,
            target_name,
            identifier,
            None,
            variant,
            force_refresh,
            notify_player,
        )
    }

    /// Assigns a skin preserving an explicit [`SkinType`] when known (e.g. from `/skins` GUI clicks)
    /// so custom/recommended/url entries never collide with player skins of the same name.
    #[allow(clippy::too_many_arguments)]
    pub fn assign_skin_with_type(
        self: &Arc<Self>,
        target_uuid: AbiUuid,
        target_name: String,
        identifier: String,
        explicit_type: Option<SkinType>,
        variant: Option<SkinVariant>,
        force_refresh: bool,
        notify_player: Option<AbiUuid>,
    ) -> Result<String, String> {
        let cfg = self.config();
        let uuid_str = format_abi_uuid(target_uuid);

        // Push previous assignment onto `/skin undo` history.
        if let Ok(Some(prev)) = self.storage.get_player_skin(&uuid_str)
            && !prev.skin_identifier.eq_ignore_ascii_case(&identifier)
        {
            let _ = self.storage.push_history(
                &uuid_str,
                prev.skin_type,
                &prev.skin_identifier,
                prev.skin_variant,
                now_epoch_secs(),
                cfg.max_history_length,
            );
        }

        // Check URL vs explicit type vs Recommended vs Custom/Stored vs Mojang Player.
        let is_url = is_skin_url(&identifier);
        let kind = if is_url {
            SkinType::Url
        } else if let Some(t) = explicit_type {
            t
        } else if self.find_recommended(&identifier).is_some() {
            SkinType::Recommended
        } else if let Ok(Some(found)) = self.storage.find_skin_by_name(&identifier) {
            found.skin_type
        } else {
            SkinType::Player
        };

        let rec = PlayerSkinRecord {
            uuid: uuid_str.clone(),
            last_known_name: target_name.clone(),
            skin_type: kind,
            skin_identifier: identifier.clone(),
            skin_variant: variant,
            updated_at: now_epoch_secs(),
        };
        self.storage.set_player_skin(&rec)?;

        // Fast sync hit?
        if !force_refresh
            && let Some(skin) = self.resolve_fresh_record_sync(&rec, &cfg)
        {
            self.active_skins
                .insert(uuid_str, ActiveSkin::from_skin_data(&skin));
            self.schedule_apply_if_online(target_uuid, target_name, skin, true);
            return Ok(format!("Skin set to <gold>{}</gold>.", rec.skin_identifier));
        }

        // Slow path: resolve asynchronously on dedicated Tokio runtime.
        let spawned = self.spawn_resolve_and_apply(
            target_uuid,
            target_name,
            kind,
            identifier.clone(),
            variant,
            force_refresh,
            true,
            notify_player,
        );
        if spawned {
            Ok(format!(
                "Fetching skin <gold>{identifier}</gold> in the background..."
            ))
        } else {
            Err("Skin fetcher runtime is shut down.".to_owned())
        }
    }

    /// Assigns a raw `(value, signature)` texture directly (used by `skinbridge.v1` FFI).
    pub fn assign_skin_raw(
        &self,
        target_uuid: AbiUuid,
        skin_name: &str,
        value: &str,
        signature: &str,
    ) -> Result<(), String> {
        let uuid_str = format_abi_uuid(target_uuid);
        let variant = decode_texture_value(value).map(|d| d.variant);
        let skin = SkinData {
            skin_key: make_skin_key(SkinType::Custom, skin_name, variant),
            skin_type: SkinType::Custom,
            display_name: skin_name.to_owned(),
            variant,
            value: value.to_owned(),
            signature: signature.to_owned(),
            fetched_at: now_epoch_secs(),
        };
        self.storage.upsert_skin(&skin)?;

        let target_name = self.get_player_name(target_uuid).unwrap_or_default();
        self.storage.set_player_skin(&PlayerSkinRecord {
            uuid: uuid_str.clone(),
            last_known_name: target_name.clone(),
            skin_type: SkinType::Custom,
            skin_identifier: skin_name.to_owned(),
            skin_variant: variant,
            updated_at: now_epoch_secs(),
        })?;
        self.active_skins
            .insert(uuid_str, ActiveSkin::from_skin_data(&skin));
        if !target_name.is_empty() {
            self.schedule_apply_if_online(target_uuid, target_name, skin, true);
        }
        Ok(())
    }

    /// Clears a player's custom skin assignment and restores their original/default skin if online.
    pub fn clear_skin(&self, target_uuid: AbiUuid) -> Result<bool, String> {
        let uuid_str = format_abi_uuid(target_uuid);
        let removed = self.storage.clear_player_skin(&uuid_str)?;
        self.active_skins.remove(&uuid_str);

        if let Some(name) = self.online_names.get(&uuid_str).map(|e| e.value().clone()) {
            let restore_props = self
                .original_properties
                .get(&uuid_str)
                .map(|e| e.value().clone())
                .unwrap_or_else(|| "[]".to_owned());
            let _ = scheduler::run_on(Owner::of_entity(target_uuid), 0, move |ctx| {
                let _ = soulshale_plugin::raw::players::set_profile(
                    ctx,
                    target_uuid,
                    &name,
                    &restore_props,
                );
                let _ = soulshale_plugin::raw::players::refresh(ctx, target_uuid, true);
                Ok(())
            });
        }
        Ok(removed)
    }

    /// Reapplies a player's current assigned/active skin if they are online.
    pub fn reapply_online_player(self: &Arc<Self>, target_uuid: AbiUuid) -> Result<bool, String> {
        let uuid_str = format_abi_uuid(target_uuid);
        let name = self
            .online_names
            .get(&uuid_str)
            .map(|e| e.value().clone())
            .or_else(|| Player::new(target_uuid).name().ok());
        let Some(name) = name else {
            return Ok(false);
        };

        if let Some(active) = self.get_active_skin(target_uuid) {
            let skin = SkinData {
                skin_key: make_skin_key(active.skin_type, &active.skin_name, None),
                skin_type: active.skin_type,
                display_name: active.skin_name,
                variant: active.decoded.as_ref().map(|d| d.variant),
                value: active.value,
                signature: active.signature,
                fetched_at: now_epoch_secs(),
            };
            self.schedule_apply_if_online(target_uuid, name, skin, true);
            return Ok(true);
        }

        if let Ok(Some(rec)) = self.storage.get_player_skin(&uuid_str) {
            self.spawn_resolve_and_apply(
                target_uuid,
                name,
                rec.skin_type,
                rec.skin_identifier,
                rec.skin_variant,
                false,
                true,
                None,
            );
            return Ok(true);
        }
        Ok(false)
    }

    /// Resolves a player target string (online player name, UUID, or cached DB player) into `(AbiUuid, name)`.
    pub fn resolve_target_player(&self, target: &str) -> Option<(AbiUuid, String)> {
        let trimmed = target.trim();
        if let Some(u) = parse_abi_uuid(trimmed) {
            let name = self.get_player_name(u).unwrap_or_else(|| trimmed.to_owned());
            return Some((u, name));
        }
        if let Ok(p) = Player::find(trimmed) {
            let name = p.name().unwrap_or_else(|_| trimmed.to_owned());
            return Some((p.uuid(), name));
        }
        for entry in &self.online_names {
            if entry.value().eq_ignore_ascii_case(trimmed)
                && let Some(u) = parse_abi_uuid(entry.key())
            {
                return Some((u, entry.value().clone()));
            }
        }
        if let Ok(Some(rec)) = self.storage.find_player_by_name(trimmed)
            && let Some(u) = parse_abi_uuid(&rec.uuid)
        {
            let name = if rec.last_known_name.is_empty() {
                trimmed.to_owned()
            } else {
                rec.last_known_name
            };
            return Some((u, name));
        }
        if let Ok(Some(uuid_str)) = self.storage.get_any_uuid_by_name(trimmed)
            && let Some(u) = parse_abi_uuid(&uuid_str)
        {
            return Some((u, trimmed.to_owned()));
        }
        None
    }

    /// Looks up a recommended skin by `skin_id` or `skin_name` (case-insensitive).
    pub fn find_recommended(&self, query: &str) -> Option<RecommendedSkin> {
        let q = query.trim().to_ascii_lowercase();
        let recs = self.recommendations.read();
        recs.iter()
            .find(|r| r.skin_id.eq_ignore_ascii_case(&q) || r.skin_name.eq_ignore_ascii_case(&q))
            .cloned()
    }

    fn resolve_fresh_record_sync(
        &self,
        rec: &PlayerSkinRecord,
        cfg: &SkinBridgeConfig,
    ) -> Option<SkinData> {
        if rec.skin_type == SkinType::Recommended
            && let Some(r) = self.find_recommended(&rec.skin_identifier)
        {
            return Some(recommended_to_skin_data(&r));
        }
        let key = rec.skin_key();
        self.storage
            .get_fresh_skin(&key, now_epoch_secs(), cfg.skin_ttl_secs(), cfg.disallow_auto_update_skin)
            .ok()
            .flatten()
            .or_else(|| {
                if rec.skin_type == SkinType::Player {
                    self.find_recommended(&rec.skin_identifier)
                        .map(|r| recommended_to_skin_data(&r))
                } else {
                    None
                }
            })
    }

    fn resolve_stored_record_sync(&self, rec: &PlayerSkinRecord) -> Option<SkinData> {
        if rec.skin_type == SkinType::Recommended
            && let Some(r) = self.find_recommended(&rec.skin_identifier)
        {
            return Some(recommended_to_skin_data(&r));
        }
        self.storage
            .get_skin_by_key(&rec.skin_key())
            .ok()
            .flatten()
            .or_else(|| self.storage.find_skin_by_name(&rec.skin_identifier).ok().flatten())
    }

    fn resolve_name_fresh_sync(&self, name: &str, cfg: &SkinBridgeConfig) -> Option<SkinData> {
        if let Some(r) = self.find_recommended(name) {
            return Some(recommended_to_skin_data(&r));
        }
        let custom_key = make_skin_key(SkinType::Custom, name, None);
        if let Ok(Some(s)) = self.storage.get_skin_by_key(&custom_key) {
            return Some(s);
        }
        let player_key = make_skin_key(SkinType::Player, name, None);
        self.storage
            .get_fresh_skin(
                &player_key,
                now_epoch_secs(),
                cfg.skin_ttl_secs(),
                cfg.disallow_auto_update_skin,
            )
            .ok()
            .flatten()
    }

    fn apply_immediately_in_ctx(
        &self,
        ctx: &Ctx<'_>,
        player: AbiUuid,
        player_name: &str,
        skin: &SkinData,
        refresh_self: bool,
    ) {
        let uuid_str = format_abi_uuid(player);
        self.active_skins
            .insert(uuid_str, ActiveSkin::from_skin_data(skin));
        let props_json = skin.to_profile_properties_json();
        if let Err(e) =
            soulshale_plugin::raw::players::set_profile(ctx, player, player_name, &props_json)
        {
            soulshale_plugin::warn!(
                "skinbridge: set_profile failed for {player_name}: {e}"
            );
            return;
        }
        if refresh_self {
            let _ = soulshale_plugin::raw::players::refresh(ctx, player, true);
            play_skin_sound(player, &self.config());
        }
    }

    /// Resolves a skin (cache/recommended/custom sync hit or async Mojang/Ely.by/MineSkin v2 fetch)
    /// and gives a signed `minecraft:player_head` stack (`1..=64`) to `recipient`.
    pub fn give_skull(
        self: &Arc<Self>,
        recipient: AbiUuid,
        identifier: String,
        amount: u32,
    ) -> Result<String, String> {
        let cfg = self.config();
        let qty = amount.clamp(1, 64);
        let is_url = is_skin_url(&identifier);

        if !is_url
            && let Some(skin) = self.resolve_name_fresh_sync(&identifier, &cfg)
        {
            self.schedule_give_skull_if_online(recipient, skin.clone(), qty);
            return Ok(format!(
                "Gave {qty}x head of <gold>{}</gold>.",
                skin.display_name
            ));
        }

        let engine = Arc::clone(self);
        let client = self.fetcher.client();
        let storage = Arc::clone(&self.storage);
        let prefix = cfg.prefix().to_owned();
        let id_clone = identifier.clone();
        let spawned = self.fetcher.spawn(async move {
            let result = if is_url {
                fetch_mineskin_url(&client, &storage, &cfg, &id_clone, None).await
            } else {
                fetch_mojang_skin(&client, &storage, &cfg, &id_clone, false).await
            };
            match result {
                Ok(skin) => {
                    engine.schedule_give_skull_if_online(recipient, skin.clone(), qty);
                    let msg = format!(
                        "{prefix}<green>Gave {qty}x head of <gold>{}</gold>!",
                        skin.display_name
                    );
                    let _ = Player::new(recipient).send(Text::mini(&msg));
                }
                Err(err) => {
                    if cfg.skull_error_cooldown_secs > 0 {
                        engine.apply_cooldown(recipient, "skull", cfg.skull_error_cooldown_secs);
                    }
                    let msg = format!("{prefix}<red>Failed to fetch skull: {err}");
                    let _ = Player::new(recipient).send(Text::mini(&msg));
                }
            }
        });
        if spawned {
            Ok(format!(
                "Fetching head <gold>{identifier}</gold> in the background..."
            ))
        } else {
            Err("Skin fetcher runtime is shut down.".to_owned())
        }
    }

    fn schedule_give_skull_if_online(&self, recipient: AbiUuid, skin: SkinData, amount: u32) {
        let _ = scheduler::run_on(Owner::of_entity(recipient), 0, move |ctx| {
            let item = crate::gui::build_skull_item(&skin, amount)?;
            ctx.player(recipient).give(&item)?;
            Ok(())
        });
    }

    fn schedule_apply_if_online(
        &self,
        player: AbiUuid,
        player_name: String,
        skin: SkinData,
        refresh_self: bool,
    ) {
        let uuid_str = format_abi_uuid(player);
        if !self.online_names.contains_key(&uuid_str) && Player::new(player).name().is_err() {
            return;
        }
        let props_json = skin.to_profile_properties_json();
        let cfg = self.config();
        let _ = scheduler::run_on(Owner::of_entity(player), 0, move |ctx| {
            let _ = soulshale_plugin::raw::players::set_profile(
                ctx,
                player,
                &player_name,
                &props_json,
            );
            if refresh_self {
                let _ = soulshale_plugin::raw::players::refresh(ctx, player, true);
                play_skin_sound(player, &cfg);
            }
            Ok(())
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_resolve_and_apply(
        self: &Arc<Self>,
        target_uuid: AbiUuid,
        target_name: String,
        kind: SkinType,
        identifier: String,
        variant: Option<SkinVariant>,
        force_refresh: bool,
        refresh_self: bool,
        notify_player: Option<AbiUuid>,
    ) -> bool {
        let engine = Arc::clone(self);
        let client = self.fetcher.client();
        let storage = Arc::clone(&self.storage);
        let cfg = self.config();
        let prefix = cfg.prefix().to_owned();

        self.fetcher.spawn(async move {
            let result = match kind {
                SkinType::Url => {
                    fetch_mineskin_url(&client, &storage, &cfg, &identifier, variant).await
                }
                _ => {
                    fetch_mojang_skin(&client, &storage, &cfg, &identifier, force_refresh).await
                }
            };

            match result {
                Ok(skin) => {
                    let uuid_str = format_abi_uuid(target_uuid);
                    engine
                        .active_skins
                        .insert(uuid_str, ActiveSkin::from_skin_data(&skin));
                    engine.schedule_apply_if_online(
                        target_uuid,
                        target_name,
                        skin.clone(),
                        refresh_self,
                    );
                    if let Some(recipient) = notify_player {
                        let msg = format!(
                            "{prefix}<green>Your skin has been updated to <gold>{}</gold>!",
                            skin.display_name
                        );
                        let _ = Player::new(recipient).send(Text::mini(&msg));
                    }
                }
                Err(err) => {
                    if let Some(recipient) = notify_player {
                        if cfg.skin_error_cooldown_secs > 0 {
                            engine.apply_cooldown(recipient, "skin", cfg.skin_error_cooldown_secs);
                        }
                        let msg = format!("{prefix}<red>Failed to fetch skin: {err}");
                        let _ = Player::new(recipient).send(Text::mini(&msg));
                    } else if cfg.debug {
                        soulshale_plugin::debug!(
                            "skinbridge: background fetch for '{identifier}' failed: {err}"
                        );
                    }
                }
            }
        })
    }
}

fn recommended_to_skin_data(rec: &RecommendedSkin) -> SkinData {
    let variant = decode_texture_value(&rec.value).map(|d| d.variant);
    SkinData {
        skin_key: make_skin_key(SkinType::Recommended, &rec.skin_id, None),
        skin_type: SkinType::Recommended,
        display_name: rec.skin_id.clone(),
        variant,
        value: rec.value.clone(),
        signature: rec.signature.clone(),
        fetched_at: now_epoch_secs(),
    }
}

fn play_skin_sound(player: AbiUuid, cfg: &SkinBridgeConfig) {
    let Some((sound_id, volume)) = cfg.parsed_sound() else {
        return;
    };
    let p = Player::new(player);
    if let Ok(pos) = p.position() {
        let _ = p.sound(&sound_id, sound_source::PLAYER, pos.pos, volume, 1.0);
    }
}
