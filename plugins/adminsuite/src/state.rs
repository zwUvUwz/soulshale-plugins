//! Shared runtime state & pure domain helpers for `adminsuite`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use dashmap::DashMap;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;

use crate::config::CmiConfigBundle;
use crate::error::AdminResult;
use crate::ext_storage::ExtStorage;
use crate::gui_homes::HomesGuiManager;
use crate::gui_kits::KitsGuiManager;
use crate::holograms::HologramManager;
use crate::i18n::{self, I18n};
use crate::model::{
    CmiLocation, MuteState, SessionState, TpaKind, TpaRequest, UserRecord, WarpEntry, format_uuid,
    now_ms,
};
use crate::playerwarps::PluginState as PlayerWarpsState;
use crate::ranks::RankRegistry;
use crate::schedules::ScheduleManager;
use crate::storage::CmiStorage;

/// Default TPA request expiry in milliseconds (60 seconds).
pub const TPA_TIMEOUT_MS: i64 = 60_000;

/// Distinguishes tracked `/invsee` (read-only) vs `/ender` (persisted on close) menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdminMenuKind {
    /// Read-only snapshot of another player's inventory.
    InvSee,
    /// Player's own ender chest (`enderchest.0..27`), saved back on close.
    EnderChest,
}

/// Core concurrent state container for `adminsuite`.
#[derive(Debug)]
pub struct AdminState {
    /// Plugin data directory (`plugins/adminsuite`).
    pub data_dir: PathBuf,
    /// Active source directory (`../CMI/` when present, else `data_dir`).
    pub source_dir: PathBuf,
    /// Active YAML/text config bundle.
    pub config: RwLock<CmiConfigBundle>,
    /// Hot-reloadable EN/VI localization catalog (`data_dir/lang/*.yml`).
    pub i18n: Arc<I18n>,
    /// Persistent warps loaded from `Saves/Warps.yml` (keyed lowercase).
    pub warps: RwLock<BTreeMap<String, WarpEntry>>,
    /// Persistent spawn location override (`data_dir/spawn.yml`).
    pub spawn_override: RwLock<Option<CmiLocation>>,
    /// Persistent jails map (`data_dir/jails.yml`, keyed lowercase).
    pub jails: RwLock<BTreeMap<String, CmiLocation>>,
    /// CMI-compatible SQLite WAL database (`cmi.sqlite.db`).
    pub storage: Arc<CmiStorage>,
    /// Extended metadata SQLite WAL database (`adminsuite_ext.db` -> `home_meta`).
    pub ext_storage: Arc<ExtStorage>,
    /// Unified PlayerWarps + Server Warps engine (`AxPlayerWarps`).
    pub playerwarps: Arc<PlayerWarpsState>,
    /// Integrated ChatColor2 engine (inspired by legacy unused `users.ChatColor` formatting).
    pub chatcolor: Arc<crate::chatcolor::ChatColorState>,
    /// Homes Chest GUI & description chat prompt manager.
    pub homes_gui: HomesGuiManager,
    /// Kits Chest GUI & preview manager.
    pub kits_gui: KitsGuiManager,
    /// Open `/invsee` & `/ender` menu tracker (prevents untracked menu dupes & persists ender chest).
    pub admin_menus: abi_support::menu::OpenMenuTracker<AdminMenuKind>,
    /// Native `minecraft:text_display` Holograms manager (`Saves/Holograms.yml`).
    pub holograms: Arc<HologramManager>,
    /// CMI Ranks & Auto-Rankup registry (`Settings/Ranks.yml`).
    pub ranks: RwLock<RankRegistry>,
    /// CMI Schedules manager (`Settings/Schedules.yml`).
    pub schedules: Arc<ScheduleManager>,
    /// Live online player sessions keyed by UUID `u128`.
    pub sessions: DashMap<u128, SessionState>,
    /// Fast username (lowercase) -> UUID lookup for online players.
    pub online_names: DashMap<String, Uuid>,
    /// Pending teleport requests keyed by target UUID `u128`.
    pub pending_tpa: DashMap<u128, TpaRequest>,
}

impl AdminState {
    /// Initializes runtime state, preferring sibling `../CMI/` when `cmi.sqlite.db` exists there.
    pub fn init(data_dir: PathBuf) -> AdminResult<Self> {
        let _ = std::fs::create_dir_all(&data_dir);
        let source_dir = CmiConfigBundle::resolve_source_dir(&data_dir);
        let config = CmiConfigBundle::load_from_dir(&source_dir);
        let i18n = i18n::load(&data_dir, &config.core.language);
        let warps = config.warps.clone();
        let db_path = source_dir.join("cmi.sqlite.db");
        let storage = Arc::new(CmiStorage::open(&db_path)?);
        let ext_storage = Arc::new(ExtStorage::open(&data_dir.join("adminsuite_ext.db"))?);
        let playerwarps = Arc::new(
            PlayerWarpsState::init(data_dir.clone())
                .map_err(|e| crate::error::AdminError::Invalid(format!("playerwarps init: {e}")))?,
        );
        let chatcolor = crate::chatcolor::init_state(&data_dir)
            .map_err(|e| crate::error::AdminError::Invalid(format!("chatcolor init: {e}")))?;
        {
            let db_sync = Arc::clone(&storage);
            let ext_sync = Arc::clone(&ext_storage);
            chatcolor.store.set_sync_hook(Arc::new(move |uuid, color| {
                let uuid_str = uuid.hyphenated().to_string();
                if let Err(e) = ext_sync.upsert_chatcolor(&uuid_str, color) {
                    soulshale_plugin::warn!(
                        "adminsuite chatcolor_prefs mirror failed for {uuid_str}: {e}"
                    );
                }
                if let Err(e) = db_sync.set_chat_color(&uuid_str, Some(color)) {
                    soulshale_plugin::warn!(
                        "adminsuite users.ChatColor mirror failed for {uuid_str}: {e}"
                    );
                }
            }));
        }
        // Auto-import any legacy CMI Saves/Warps.yml entries as Server Warps (idempotent).
        let _ = playerwarps.import_cmi_warps(&warps);
        let holograms = Arc::new(HologramManager::load(&source_dir));
        let ranks = RankRegistry::load(&source_dir);
        let schedules = Arc::new(ScheduleManager::load(&source_dir));
        let spawn_override = load_spawn(&data_dir);
        let jails = load_jails(&data_dir);

        Ok(Self {
            data_dir,
            source_dir,
            config: RwLock::new(config),
            i18n,
            warps: RwLock::new(warps),
            spawn_override: RwLock::new(spawn_override),
            jails: RwLock::new(jails),
            storage,
            ext_storage,
            playerwarps,
            chatcolor,
            homes_gui: HomesGuiManager::new(),
            kits_gui: KitsGuiManager::new(),
            admin_menus: abi_support::menu::OpenMenuTracker::new(),
            holograms,
            ranks: RwLock::new(ranks),
            schedules,
            sessions: DashMap::new(),
            online_names: DashMap::new(),
            pending_tpa: DashMap::new(),
        })
    }

    /// Reloads all CMI YAML/text configs, warps, spawn override, and jails from disk.
    pub fn reload_configs(&self) -> Vec<String> {
        let new_cfg = CmiConfigBundle::load_from_dir(&self.source_dir);
        let mut warnings = new_cfg.warnings.clone();
        let new_warps = new_cfg.warps.clone();
        let new_lang = new_cfg.core.language.clone();
        *self.config.write() = new_cfg;
        self.i18n.set_locale(&new_lang);
        *self.warps.write() = new_warps.clone();
        *self.spawn_override.write() = load_spawn(&self.data_dir);
        *self.jails.write() = load_jails(&self.data_dir);
        if let Ok(pw_warns) = self.playerwarps.reload_config() {
            warnings.extend(pw_warns);
        }
        if let Err(e) = self.chatcolor.reload() {
            warnings.push(format!("chatcolor reload failed: {e}"));
        }
        let _ = self.playerwarps.import_cmi_warps(&new_warps);
        let _ = self.holograms.reload();
        *self.ranks.write() = RankRegistry::load(&self.source_dir);
        let _ = self.schedules.reload();
        warnings
    }

    /// Handles player login ban check. Returns `Some(reason_text)` if banned and refused.
    pub fn check_ban_on_login(&self, uuid: Uuid, username: &str, now: i64) -> Option<String> {
        let uuid_str = format_uuid(uuid);
        let record = self
            .storage
            .get_user_by_uuid(&uuid_str)
            .ok()
            .flatten()
            .or_else(|| self.storage.get_user_by_name(username).ok().flatten())?;
        if !record.is_banned(now) {
            return None;
        }
        let reason = record
            .ban_reason
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Banned by an operator.");
        let until_text = match record.banned_until {
            Some(until) if until > now => {
                crate::model::format_duration_ms(until - now)
            }
            _ => "permanent".to_owned(),
        };
        let by = record.banned_by.as_deref().unwrap_or("Console");
        Some(format!(
            "You are banned from this server!\nReason: {reason}\nBy: {by}\nDuration: {until_text}"
        ))
    }

    /// Initializes session state and updates `LastLoginTime`/`Ips` on join.
    pub fn on_join(&self, uuid: Uuid, username: &str, ip: Option<&str>) -> AdminResult<SessionState> {
        let now = now_ms();
        let uuid_str = format_uuid(uuid);
        let record = self.storage.record_login(&uuid_str, username, ip, now)?;
        let session = SessionState::from_record(&record, username.to_owned(), now);
        self.sessions.insert(uuid.to_u128(), session.clone());
        self.online_names.insert(username.to_ascii_lowercase(), uuid);
        Ok(session)
    }

    /// Persists quit metadata (`LastLogoffTime`, `TotalPlayTime`, `LogOutLocation`, `Flying`)
    /// and clears volatile session entries.
    pub fn on_quit(&self, uuid: Uuid, logout_loc: Option<&CmiLocation>) {
        let now = now_ms();
        let uuid_str = format_uuid(uuid);
        if let Some((_, session)) = self.sessions.remove(&uuid.to_u128()) {
            self.online_names.remove(&session.username.to_ascii_lowercase());
            let total_playtime = session.live_playtime_ms(now);
            let _ = self
                .storage
                .record_quit(&uuid_str, now, total_playtime, logout_loc, session.is_flying);
            if let Ok(Some(rec)) = self.storage.get_user_by_uuid(&uuid_str) {
                let dt = chrono::Utc::now();
                let date_int = dt.format("%Y%m%d").to_string().parse::<i32>().unwrap_or(0);
                let hour = dt.format("%H").to_string().parse::<usize>().unwrap_or(0);
                let delta = (now - session.join_time_ms).max(0);
                if date_int > 0 && delta > 0 {
                    let _ = self.storage.save_playtime_hour(rec.id, date_int, hour, delta);
                }
            }
        }
        self.pending_tpa.remove(&uuid.to_u128());
    }

    /// Records a player's death location in memory and SQLite.
    pub fn on_death(&self, uuid: Uuid, loc: &CmiLocation) {
        let uuid_str = format_uuid(uuid);
        if let Some(mut session) = self.sessions.get_mut(&uuid.to_u128()) {
            session.death_location = Some(loc.clone());
        }
        let _ = self.storage.set_death_location(&uuid_str, loc);
    }

    /// Stores a player's pre-teleport location for `/back`.
    pub fn record_back_location(&self, uuid: Uuid, loc: &CmiLocation) {
        let uuid_str = format_uuid(uuid);
        if let Some(mut session) = self.sessions.get_mut(&uuid.to_u128()) {
            session.back_location = Some(loc.clone());
        }
        let _ = self.storage.set_teleport_location(&uuid_str, loc);
    }

    /// Marks user activity, clearing AFK if `clear_afk` is true. Returns `true` if player left AFK.
    pub fn mark_activity(&self, uuid: Uuid, clear_afk: bool) -> bool {
        let now = now_ms();
        if let Some(mut session) = self.sessions.get_mut(&uuid.to_u128()) {
            session.last_activity_ms = now;
            if clear_afk && session.is_afk {
                session.is_afk = false;
                return true;
            }
        }
        false
    }

    /// Toggles AFK state for `uuid`. Returns the new AFK boolean.
    pub fn toggle_afk(&self, uuid: Uuid) -> bool {
        let now = now_ms();
        if let Some(mut session) = self.sessions.get_mut(&uuid.to_u128()) {
            session.is_afk = !session.is_afk;
            session.last_activity_ms = now;
            return session.is_afk;
        }
        false
    }

    /// Runs automatic idle detection across all online sessions.
    /// Returns UUIDs that transitioned into AFK on this sweep.
    pub fn sweep_auto_afk(&self, now: i64) -> Vec<Uuid> {
        let cfg = self.config.read();
        if !cfg.afk.enabled || cfg.afk.auto_afk_in_secs == 0 {
            return Vec::new();
        }
        let threshold_ms = (cfg.afk.auto_afk_in_secs as i64).saturating_mul(1_000);
        let disabled = cfg.afk.disabled_worlds.clone();
        drop(cfg);

        let mut entered = Vec::new();
        for mut entry in self.sessions.iter_mut() {
            let uuid = Uuid::from_u128(*entry.key());
            let s = entry.value_mut();
            if s.is_afk {
                continue;
            }
            if let Some((ref world, _, _, _)) = s.last_pos
                && disabled.contains(&world.to_ascii_lowercase())
            {
                continue;
            }
            if now.saturating_sub(s.last_activity_ms) >= threshold_ms {
                s.is_afk = true;
                entered.push(uuid);
            }
        }
        entered
    }

    /// Sets or updates a player's vanish status in memory and DB.
    pub fn set_vanish(&self, uuid: Uuid, vanished: bool) {
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.is_vanished = vanished;
        }
        let _ = self.storage.set_vanish(&format_uuid(uuid), vanished);
    }

    /// Sets or updates a player's god-mode status in memory and DB.
    pub fn set_god(&self, uuid: Uuid, god: bool) {
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.is_god = god;
        }
        let _ = self.storage.set_god(&format_uuid(uuid), god);
    }

    /// Sets or updates a player's fly status in memory and DB.
    pub fn set_flying(&self, uuid: Uuid, flying: bool) {
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.is_flying = flying;
        }
        let _ = self.storage.set_flying(&format_uuid(uuid), flying);
    }

    /// Sets or clears a player's nickname in memory and DB.
    pub fn set_nickname(&self, uuid: Uuid, nickname: Option<&str>) {
        let cleaned = nickname.filter(|s| !s.trim().is_empty());
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.nickname = cleaned.map(ToOwned::to_owned);
            s.display_name = cleaned.map(ToOwned::to_owned);
        }
        let _ = self.storage.set_nickname(&format_uuid(uuid), cleaned);
    }

    /// Sets or clears a player's mute state in memory and DB.
    pub fn set_mute(&self, uuid: Uuid, username: &str, mute: Option<MuteState>) -> AdminResult<()> {
        let encoded = mute.as_ref().map(MuteState::format_cmi);
        self.storage
            .set_mute(&format_uuid(uuid), username, encoded.as_deref())?;
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.mute = mute;
        }
        Ok(())
    }

    /// Sets or clears a player's jail state in memory and DB.
    pub fn set_jail(
        &self,
        uuid: Uuid,
        username: &str,
        jail_name: Option<&str>,
        until_ms: Option<i64>,
        reason: Option<&str>,
    ) -> AdminResult<()> {
        self.storage
            .set_jail(&format_uuid(uuid), username, jail_name, until_ms, reason)?;
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.jail = jail_name.map(|j| (j.to_owned(), until_ms.unwrap_or(0)));
        }
        Ok(())
    }

    /// Stores a pending TPA request for `target`.
    pub fn create_tpa(&self, sender: Uuid, sender_name: &str, target: Uuid, kind: TpaKind) {
        let now = now_ms();
        self.pending_tpa.insert(
            target.to_u128(),
            TpaRequest {
                sender,
                sender_name: sender_name.to_owned(),
                kind,
                created_ms: now,
                expires_ms: now + TPA_TIMEOUT_MS,
            },
        );
    }

    /// Takes a valid (non-expired) pending TPA request addressed to `target`.
    pub fn take_tpa(&self, target: Uuid, now: i64) -> Option<TpaRequest> {
        let (_, req) = self.pending_tpa.remove(&target.to_u128())?;
        (req.expires_ms >= now).then_some(req)
    }

    /// Cancels any pending TPA request sent by `sender`. Returns target UUID if cancelled.
    pub fn cancel_tpa_by_sender(&self, sender: Uuid) -> Option<Uuid> {
        let target_key = self
            .pending_tpa
            .iter()
            .find(|e| e.value().sender.to_u128() == sender.to_u128())
            .map(|e| *e.key())?;
        self.pending_tpa.remove(&target_key);
        Some(Uuid::from_u128(target_key))
    }

    /// Sets or updates the global spawn override and persists it to `data_dir/spawn.yml`.
    pub fn set_spawn_override(&self, loc: CmiLocation) -> AdminResult<()> {
        let path = self.data_dir.join("spawn.yml");
        let yaml = serde_yaml::to_string(&loc)?;
        std::fs::write(path, yaml)?;
        *self.spawn_override.write() = Some(loc);
        Ok(())
    }

    /// Adds or inspired by a warp and saves `Saves/Warps.yml`.
    pub fn set_warp(&self, warp: WarpEntry) -> AdminResult<()> {
        let mut guard = self.warps.write();
        guard.insert(warp.name.to_ascii_lowercase(), warp);
        self.config.read().save_warps(&guard)
    }

    /// Removes a warp (case-insensitive) and saves `Saves/Warps.yml`.
    pub fn delete_warp(&self, name: &str) -> AdminResult<bool> {
        let mut guard = self.warps.write();
        let removed = guard.remove(&name.to_ascii_lowercase()).is_some();
        if removed {
            self.config.read().save_warps(&guard)?;
        }
        Ok(removed)
    }

    /// Finds a warp by name (case-insensitive).
    #[must_use]
    pub fn get_warp(&self, name: &str) -> Option<WarpEntry> {
        self.warps
            .read()
            .get(&name.to_ascii_lowercase())
            .cloned()
    }

    /// Saves a named jail location to `data_dir/jails.yml`.
    pub fn set_jail_location(&self, name: &str, loc: CmiLocation) -> AdminResult<()> {
        let mut guard = self.jails.write();
        guard.insert(name.to_ascii_lowercase(), loc);
        let yaml = serde_yaml::to_string(&*guard)?;
        std::fs::write(self.data_dir.join("jails.yml"), yaml)?;
        Ok(())
    }

    /// Looks up a user record by online name, DB name, or UUID string.
    #[must_use]
    pub fn find_user_record(&self, name_or_uuid: &str) -> Option<UserRecord> {
        if let Some(u) = self.online_names.get(&name_or_uuid.to_ascii_lowercase())
            && let Ok(Some(rec)) = self.storage.get_user_by_uuid(&format_uuid(*u))
        {
            return Some(rec);
        }
        if let Ok(Some(rec)) = self.storage.get_user_by_name(name_or_uuid) {
            return Some(rec);
        }
        self.storage.get_user_by_uuid(name_or_uuid).ok().flatten()
    }

    /// Checks whether `receiver` is ignoring `sender`.
    #[must_use]
    pub fn is_ignoring(&self, receiver: Uuid, sender: Uuid) -> bool {
        let sender_str = format_uuid(sender).to_ascii_lowercase();
        if let Some(s) = self.sessions.get(&receiver.to_u128()) {
            return s.ignores.iter().any(|x| x == &sender_str);
        }
        false
    }

    /// Resolves whether `player` is currently vanished.
    #[must_use]
    pub fn is_vanished(&self, uuid: Uuid) -> bool {
        self.sessions
            .get(&uuid.to_u128())
            .is_some_and(|s| s.is_vanished)
    }

    /// Resolves whether `player` is currently AFK.
    #[must_use]
    pub fn is_afk(&self, uuid: Uuid) -> bool {
        self.sessions.get(&uuid.to_u128()).is_some_and(|s| s.is_afk)
    }

    /// Resolves whether `player` currently has god mode enabled.
    #[must_use]
    pub fn is_god(&self, uuid: Uuid) -> bool {
        self.sessions.get(&uuid.to_u128()).is_some_and(|s| s.is_god)
    }

    /// Sets a player's rank in memory and `cmi.sqlite.db`.
    pub fn set_rank(&self, uuid: Uuid, username: &str, rank: &str) -> AdminResult<()> {
        self.storage.set_rank(&format_uuid(uuid), username, rank)?;
        if let Some(mut s) = self.sessions.get_mut(&uuid.to_u128()) {
            s.rank = Some(rank.to_owned());
        }
        Ok(())
    }

    /// Resolves `%cmi_<params>%` placeholders.
    #[must_use]
    pub fn resolve_placeholder(&self, player: Option<Uuid>, params: &str) -> Option<String> {
        let now = now_ms();
        match params {
            "server_tps" | "tps_1" | "tps_60" | "tps_300" => {
                let tps = soulshale_plugin::server::stats()
                    .ok()
                    .map(|s| s.tps.clamp(0.0, s.tick_rate.max(20.0)))
                    .unwrap_or(20.0);
                Some(format!("{tps:.2}"))
            }
            "server_online" => {
                let n = soulshale_plugin::server::stats()
                    .ok()
                    .map(|s| s.online as usize)
                    .unwrap_or_else(|| self.sessions.len());
                Some(n.to_string())
            }
            "afk_count" => {
                let count = self.sessions.iter().filter(|e| e.value().is_afk).count();
                Some(count.to_string())
            }
            "server_vanished" => {
                let count = self.sessions.iter().filter(|e| e.value().is_vanished).count();
                Some(count.to_string())
            }
            "user_name" => {
                let u = player?;
                if let Some(s) = self.sessions.get(&u.to_u128()) {
                    return Some(s.username.clone());
                }
                self.storage
                    .get_user_by_uuid(&format_uuid(u))
                    .ok()
                    .flatten()
                    .map(|r| r.username)
            }
            "user_rank" | "user_rank_name" => {
                let u = player?;
                if let Some(s) = self.sessions.get(&u.to_u128())
                    && let Some(ref r) = s.rank
                {
                    return Some(r.clone());
                }
                self.storage
                    .get_user_by_uuid(&format_uuid(u))
                    .ok()
                    .flatten()
                    .and_then(|r| r.rank)
                    .or_else(|| self.ranks.read().default_rank().map(|r| r.name.clone()))
            }
            "user_rank_displayname" => {
                let u = player?;
                let rname = self.resolve_placeholder(Some(u), "user_rank")?;
                Some(
                    self.ranks
                        .read()
                        .get(&rname)
                        .map(|r| r.display_name.clone())
                        .unwrap_or(rname),
                )
            }
            "user_nickname" => {
                let u = player?;
                if let Some(s) = self.sessions.get(&u.to_u128()) {
                    return Some(
                        s.nickname
                            .clone()
                            .unwrap_or_else(|| s.username.clone()),
                    );
                }
                let rec = self.storage.get_user_by_uuid(&format_uuid(u)).ok().flatten()?;
                Some(rec.nickname.unwrap_or(rec.username))
            }
            "user_display_name" => {
                let u = player?;
                if let Some(s) = self.sessions.get(&u.to_u128()) {
                    return Some(
                        s.display_name
                            .clone()
                            .or_else(|| s.nickname.clone())
                            .unwrap_or_else(|| s.username.clone()),
                    );
                }
                let rec = self.storage.get_user_by_uuid(&format_uuid(u)).ok().flatten()?;
                Some(
                    rec.display_name
                        .or(rec.nickname)
                        .unwrap_or(rec.username),
                )
            }
            "user_playtime_hours" | "user_playtime_hoursf" => {
                let u = player?;
                let ms = if let Some(s) = self.sessions.get(&u.to_u128()) {
                    s.live_playtime_ms(now)
                } else {
                    self.storage
                        .get_user_by_uuid(&format_uuid(u))
                        .ok()
                        .flatten()
                        .map_or(0, |r| r.total_play_time)
                };
                Some(format!("{:.2}", (ms as f64) / 3_600_000.0))
            }
            "user_playtime_formatted" => {
                let u = player?;
                let ms = if let Some(s) = self.sessions.get(&u.to_u128()) {
                    s.live_playtime_ms(now)
                } else {
                    self.storage
                        .get_user_by_uuid(&format_uuid(u))
                        .ok()
                        .flatten()
                        .map_or(0, |r| r.total_play_time)
                };
                Some(crate::model::format_duration_ms(ms))
            }
            "user_is_afk" | "user_afk" => {
                let u = player?;
                Some(if self.is_afk(u) { "true" } else { "false" }.to_owned())
            }
            "user_is_vanished" | "user_vanished" => {
                let u = player?;
                Some(if self.is_vanished(u) { "true" } else { "false" }.to_owned())
            }
            "user_god" => {
                let u = player?;
                Some(if self.is_god(u) { "true" } else { "false" }.to_owned())
            }
            "user_muted" => {
                let u = player?;
                let muted = self
                    .sessions
                    .get(&u.to_u128())
                    .is_some_and(|s| s.is_muted(now));
                Some(if muted { "true" } else { "false" }.to_owned())
            }
            "user_jailed" => {
                let u = player?;
                let jailed = self
                    .sessions
                    .get(&u.to_u128())
                    .is_some_and(|s| s.is_jailed(now));
                Some(if jailed { "true" } else { "false" }.to_owned())
            }
            "user_home_count" | "user_homeamount" => {
                let u = player?;
                if let Some(s) = self.sessions.get(&u.to_u128()) {
                    return Some(s.home_count.to_string());
                }
                let count = self
                    .storage
                    .get_user_by_uuid(&format_uuid(u))
                    .ok()
                    .flatten()
                    .map_or(0, |r| r.homes_map().len());
                Some(count.to_string())
            }
            _ => None,
        }
    }
}

fn load_spawn(data_dir: &std::path::Path) -> Option<CmiLocation> {
    let raw = std::fs::read_to_string(data_dir.join("spawn.yml")).ok()?;
    serde_yaml::from_str::<CmiLocation>(&raw).ok()
}

fn load_jails(data_dir: &std::path::Path) -> BTreeMap<String, CmiLocation> {
    let Ok(raw) = std::fs::read_to_string(data_dir.join("jails.yml")) else {
        return BTreeMap::new();
    };
    serde_yaml::from_str::<BTreeMap<String, CmiLocation>>(&raw).unwrap_or_default()
}
