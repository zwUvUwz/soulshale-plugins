//! Atomic anti-dupe trade state machine, request queue, toggle persistence, and trade history
//! logger.
//!
//! All invariants are enforced inside a single mutex-guarded state transition so concurrent
//! clicks, disconnects, reloads, and timeouts can NEVER duplicate or lose items/currencies:
//! 1. Modifying any offered item or currency **immediately** cancels both players' ready flags
//!    and resets the anti-scam countdown.
//! 2. Completion requires BOTH players ready AND the full countdown elapsed.
//! 3. Completion validates online status, inventory space, and currency balances BEFORE mutating
//!    balances, and atomically rolls back any partial withdrawal on failure.
//! 4. Closing, quitting, aborting, or disabling cleanly returns all offered items to their owners.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use abi_support::menu::PlayerKey;
use chrono::Utc;
use parking_lot::Mutex;
use soulshale_plugin::abi::Uuid;

use crate::config::{ConfigBundle, CurrenciesConfig, MainConfig, ToggledFile};
use crate::economy::{ChargeOutcome, CurrencyBackend};
use crate::error::{TradeError, TradeResult};

/// Compares two Soulshale ABI `Uuid` values for equality.
#[inline]
#[must_use]
pub fn uuid_eq(a: Uuid, b: Uuid) -> bool {
    a.hi == b.hi && a.lo == b.lo
}

/// Canonical hyphenated UUID formatting for `toggled.yml` and history logs.
#[must_use]
pub fn format_uuid(u: Uuid) -> String {
    let bytes = abi_support::ffi::uuid_to_bytes(u);
    let mut hex = String::with_capacity(36);
    for (i, b) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            hex.push('-');
        }
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Snapshot of an offered item stored safely inside the trade session state machine.
///
/// Storing SNBT alongside lightweight metadata allows atomic transfer, safe refund on
/// close/quit/disable, and deterministic unit testing without live host handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferedItem {
    /// Material id (e.g. `minecraft:diamond`).
    pub material: String,
    /// Stack amount (`1..=99`).
    pub count: u32,
    /// Optional custom model data integer.
    pub custom_model_data: Option<i32>,
    /// Optional plain display name for blacklist matching and summary display.
    pub display_name: String,
    /// Full serialized SNBT representation for lossless restoration.
    pub snbt: String,
}

impl OfferedItem {
    /// Human-readable label used in trade summaries and history logs.
    #[must_use]
    pub fn label(&self) -> String {
        if !self.display_name.is_empty() {
            self.display_name.clone()
        } else {
            self.material
                .strip_prefix("minecraft:")
                .unwrap_or(&self.material)
                .replace('_', " ")
        }
    }
}

/// One side of a two-player trade session.
#[derive(Clone, Debug)]
pub struct TradeSide {
    /// Player UUID.
    pub player: Uuid,
    /// Cached username for summaries and logs.
    pub name: String,
    /// Offered items keyed by logical offer slot index (`0..own_slots.len()`).
    pub items: BTreeMap<usize, OfferedItem>,
    /// Offered currency amounts keyed by canonical currency id (e.g. `Vault`, `PlayerPoints`).
    pub currencies: BTreeMap<String, f64>,
    /// Whether this player has clicked confirm/ready.
    pub ready: bool,
    /// Available empty slots in this player's inventory (updated on sync / validation).
    pub free_inv_slots: usize,
}

impl TradeSide {
    /// Creates an empty trade side for `player`.
    #[must_use]
    pub fn new(player: Uuid, name: impl Into<String>, free_inv_slots: usize) -> Self {
        Self {
            player,
            name: name.into(),
            items: BTreeMap::new(),
            currencies: BTreeMap::new(),
            ready: false,
            free_inv_slots,
        }
    }

    /// Returns total number of offered item stacks.
    #[must_use]
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// Returns offered amount for `currency` (case-insensitive lookup).
    #[must_use]
    pub fn currency_amount(&self, currency: &str) -> f64 {
        self.currencies
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(currency))
            .map_or(0.0, |(_, v)| *v)
    }

    /// Sets offered amount for `currency` (removes entry if `<= 0`).
    pub fn set_currency(&mut self, currency: &str, amount: f64) {
        self.currencies.retain(|k, _| !k.eq_ignore_ascii_case(currency));
        if amount > 0.0 && amount.is_finite() {
            self.currencies.insert(currency.to_owned(), amount);
        }
    }
}

/// Phase of a trade session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradePhase {
    /// Players are actively adding/removing items or currencies.
    Negotiating,
    /// Both players are ready and the anti-scam countdown is running.
    Countdown {
        /// Remaining whole seconds before atomic completion.
        remaining_secs: u64,
    },
    /// Trade completed and committed atomically.
    Completed,
    /// Trade aborted/cancelled and all items returned.
    Aborted,
}

/// Active two-player trade session.
#[derive(Clone, Debug)]
pub struct TradeSession {
    /// Monotonic unique session id.
    pub id: u64,
    /// Initiating player side (A).
    pub side_a: TradeSide,
    /// Accepting player side (B).
    pub side_b: TradeSide,
    /// Current state-machine phase.
    pub phase: TradePhase,
    /// Maximum number of offer slots per side.
    pub max_slots: usize,
    /// Configured anti-scam countdown duration in seconds.
    pub confirm_seconds: u64,
    /// Unix epoch millis when the current countdown began (if active).
    pub countdown_started_ms: Option<i64>,
    /// Epoch millis of session creation.
    pub created_ms: i64,
}

impl TradeSession {
    /// Returns `true` if `player` is part of this session.
    #[must_use]
    pub fn contains(&self, player: Uuid) -> bool {
        uuid_eq(self.side_a.player, player) || uuid_eq(self.side_b.player, player)
    }

    /// Returns a reference to `player`'s side and the partner's side.
    #[must_use]
    pub fn sides_for(&self, player: Uuid) -> Option<(&TradeSide, &TradeSide)> {
        if uuid_eq(self.side_a.player, player) {
            Some((&self.side_a, &self.side_b))
        } else if uuid_eq(self.side_b.player, player) {
            Some((&self.side_b, &self.side_a))
        } else {
            None
        }
    }

    /// Returns mutable reference to `player`'s side and immutable access to partner info.
    #[must_use]
    pub fn side_mut(&mut self, player: Uuid) -> Option<&mut TradeSide> {
        if uuid_eq(self.side_a.player, player) {
            Some(&mut self.side_a)
        } else if uuid_eq(self.side_b.player, player) {
            Some(&mut self.side_b)
        } else {
            None
        }
    }

    /// Returns partner UUID for `player`.
    #[must_use]
    pub fn partner_of(&self, player: Uuid) -> Option<Uuid> {
        if uuid_eq(self.side_a.player, player) {
            Some(self.side_b.player)
        } else if uuid_eq(self.side_b.player, player) {
            Some(self.side_a.player)
        } else {
            None
        }
    }

    /// Resets both players' ready states and cancels any active countdown (anti-scam invariant).
    pub fn reset_ready_and_countdown(&mut self) {
        self.side_a.ready = false;
        self.side_b.ready = false;
        self.phase = TradePhase::Negotiating;
        self.countdown_started_ms = None;
    }

    /// Inserts or replaces an item in `player`'s offer slot and resets ready/countdown.
    pub fn set_offer_item(
        &mut self,
        player: Uuid,
        slot_idx: usize,
        item: Option<OfferedItem>,
        prevent_full: bool,
    ) -> TradeResult<Option<OfferedItem>> {
        if slot_idx >= self.max_slots {
            return Err(TradeError::InvalidSlot);
        }
        if !matches!(self.phase, TradePhase::Negotiating | TradePhase::Countdown { .. }) {
            return Err(TradeError::SessionNotFound);
        }
        let is_a = if uuid_eq(self.side_a.player, player) {
            true
        } else if uuid_eq(self.side_b.player, player) {
            false
        } else {
            return Err(TradeError::SessionNotFound);
        };

        if let Some(ref _new_item) = item && prevent_full {
            let (own, partner) = if is_a {
                (&self.side_a, &self.side_b)
            } else {
                (&self.side_b, &self.side_a)
            };
            let adding_new_slot = !own.items.contains_key(&slot_idx);
            let projected = own.items.len() + usize::from(adding_new_slot);
            if projected > partner.free_inv_slots {
                return Err(TradeError::InventoryFull);
            }
        }

        let side = if is_a {
            &mut self.side_a
        } else {
            &mut self.side_b
        };
        let previous = match item {
            Some(new_item) => side.items.insert(slot_idx, new_item),
            None => side.items.remove(&slot_idx),
        };
        // Anti-scam invariant: ANY modification immediately un-readies both sides and resets timer.
        self.reset_ready_and_countdown();
        Ok(previous)
    }

    /// Sets `player`'s offered currency amount and resets ready/countdown.
    pub fn set_offer_currency(
        &mut self,
        player: Uuid,
        currency: &str,
        amount: f64,
    ) -> TradeResult<()> {
        if !matches!(self.phase, TradePhase::Negotiating | TradePhase::Countdown { .. }) {
            return Err(TradeError::SessionNotFound);
        }
        let side = self.side_mut(player).ok_or(TradeError::SessionNotFound)?;
        side.set_currency(currency, amount);
        self.reset_ready_and_countdown();
        Ok(())
    }

    /// Toggles `player`'s ready status. Starts the anti-scam countdown when both are ready.
    pub fn toggle_ready(&mut self, player: Uuid, now_ms: i64) -> TradeResult<TradePhase> {
        if !matches!(self.phase, TradePhase::Negotiating | TradePhase::Countdown { .. }) {
            return Err(TradeError::SessionNotFound);
        }
        let side = self.side_mut(player).ok_or(TradeError::SessionNotFound)?;
        side.ready = !side.ready;
        if self.side_a.ready && self.side_b.ready {
            self.phase = TradePhase::Countdown {
                remaining_secs: self.confirm_seconds,
            };
            self.countdown_started_ms = Some(now_ms);
        } else {
            self.phase = TradePhase::Negotiating;
            self.countdown_started_ms = None;
        }
        Ok(self.phase)
    }

    /// Advances the anti-scam countdown using wall-clock `now_ms`.
    /// Returns `true` when the countdown reaches zero and the trade is ready to commit.
    pub fn tick_countdown(&mut self, now_ms: i64) -> bool {
        let TradePhase::Countdown { .. } = self.phase else {
            return false;
        };
        let Some(started) = self.countdown_started_ms else {
            return false;
        };
        if !(self.side_a.ready && self.side_b.ready) {
            self.reset_ready_and_countdown();
            return false;
        }
        let elapsed_secs = ((now_ms - started).max(0) as u64) / 1_000;
        if elapsed_secs >= self.confirm_seconds {
            self.phase = TradePhase::Countdown { remaining_secs: 0 };
            true
        } else {
            self.phase = TradePhase::Countdown {
                remaining_secs: self.confirm_seconds - elapsed_secs,
            };
            false
        }
    }
}

/// Pending trade request from `sender` to `receiver`.
#[derive(Clone, Debug)]
pub struct PendingRequest {
    /// Request sender UUID.
    pub sender: Uuid,
    /// Cached sender username.
    pub sender_name: String,
    /// Request receiver UUID.
    pub receiver: Uuid,
    /// Cached receiver username.
    pub receiver_name: String,
    /// Epoch millis when the request expires.
    pub expires_at_ms: i64,
}

/// Snapshot of player context used for pre-trade validation.
#[derive(Clone, Debug)]
pub struct PlayerCheckCtx {
    /// Player UUID.
    pub uuid: Uuid,
    /// Player username.
    pub name: String,
    /// World folder name.
    pub world: String,
    /// Position `(x, y, z)`.
    pub pos: (f64, f64, f64),
    /// Gamemode name (`SURVIVAL`, `CREATIVE`, `SPECTATOR`, etc.).
    pub gamemode: String,
    /// Optional IP address string.
    pub ip: Option<String>,
    /// Empty inventory slot count.
    pub free_inv_slots: usize,
}

/// Refund payload returned when a trade is aborted or rolled back.
#[derive(Clone, Debug)]
pub struct TradeRefund {
    /// Session id that ended.
    pub session_id: u64,
    /// Player A UUID and name.
    pub player_a: Uuid,
    /// Player A username.
    pub name_a: String,
    /// Items to return to Player A.
    pub items_a: Vec<OfferedItem>,
    /// Player B UUID and name.
    pub player_b: Uuid,
    /// Player B username.
    pub name_b: String,
    /// Items to return to Player B.
    pub items_b: Vec<OfferedItem>,
    /// Human-readable reason for abort/rollback.
    pub reason: String,
}

/// Completed atomic settlement ready to deliver items to each player.
#[derive(Clone, Debug)]
pub struct TradeSettlement {
    /// Session id that completed.
    pub session_id: u64,
    /// Player A UUID.
    pub player_a: Uuid,
    /// Player A username.
    pub name_a: String,
    /// Items Player A gives (delivered to B).
    pub items_from_a: Vec<OfferedItem>,
    /// Player B UUID.
    pub player_b: Uuid,
    /// Player B username.
    pub name_b: String,
    /// Items Player B gives (delivered to A).
    pub items_from_b: Vec<OfferedItem>,
    /// Net currency transfers completed: `(from_uuid, to_uuid, currency, gross, after_tax, fee)`.
    pub currency_transfers: Vec<(Uuid, Uuid, String, f64, f64, f64)>,
}

/// Outcome of attempting to atomically complete a trade session.
#[derive(Clone, Debug)]
pub enum CompletionOutcome {
    /// Trade succeeded; deliver items and log history.
    Committed(TradeSettlement),
    /// Trade failed validation or currency transfer; rolled back cleanly, refund items.
    RolledBack {
        /// Refund payload containing every item to return to its original owner.
        refund: TradeRefund,
        /// Error describing why completion failed.
        error: String,
    },
}

#[derive(Debug)]
struct EngineInner {
    sessions: HashMap<u64, TradeSession>,
    player_to_session: HashMap<PlayerKey, u64>,
    requests: Vec<PendingRequest>,
    toggled_off: HashSet<String>,
}

/// Thread-safe coordinator for trade requests, active sessions, toggles, and history logging.
#[derive(Debug)]
pub struct TradeEngine {
    next_session_id: AtomicU64,
    inner: Mutex<EngineInner>,
    toggled_path: PathBuf,
    history_path: PathBuf,
}

impl TradeEngine {
    /// Creates a new trade engine loading `toggled.yml` from `toggled_path`.
    #[must_use]
    pub fn new(toggled_path: PathBuf, history_path: PathBuf) -> Self {
        let toggled = ToggledFile::load(&toggled_path);
        let toggled_off = toggled.toggled.into_iter().collect();
        Self {
            next_session_id: AtomicU64::new(1),
            inner: Mutex::new(EngineInner {
                sessions: HashMap::new(),
                player_to_session: HashMap::new(),
                requests: Vec::new(),
                toggled_off,
            }),
            toggled_path,
            history_path,
        }
    }

    /// Returns `true` if `player` is currently in an active trade session.
    #[must_use]
    pub fn is_trading(&self, player: Uuid) -> bool {
        self.inner
            .lock()
            .player_to_session
            .contains_key(&PlayerKey::from(player))
    }

    /// Returns the number of active trade sessions.
    #[must_use]
    pub fn active_trades(&self) -> usize {
        self.inner.lock().sessions.len()
    }

    /// Returns `true` if `player` has disabled incoming trade requests.
    #[must_use]
    pub fn is_toggled_off(&self, player: Uuid) -> bool {
        self.inner.lock().toggled_off.contains(&format_uuid(player))
    }

    /// Toggles incoming trade requests for `player` and persists `toggled.yml`.
    /// Returns `true` if trades are now **enabled** (accepting), `false` if **disabled**.
    pub fn toggle_player(&self, player: Uuid) -> TradeResult<bool> {
        let key = format_uuid(player);
        let (enabled, snapshot) = {
            let mut g = self.inner.lock();
            let now_enabled = if g.toggled_off.remove(&key) {
                true
            } else {
                g.toggled_off.insert(key);
                false
            };
            let mut list: Vec<String> = g.toggled_off.iter().cloned().collect();
            list.sort();
            (now_enabled, ToggledFile { toggled: list })
        };
        snapshot.save(&self.toggled_path)?;
        Ok(enabled)
    }

    /// Validates trade eligibility between `sender` and `receiver`.
    pub fn validate_pair(
        &self,
        cfg: &MainConfig,
        sender: &PlayerCheckCtx,
        receiver: &PlayerCheckCtx,
        ignore_toggle: bool,
    ) -> TradeResult<()> {
        if uuid_eq(sender.uuid, receiver.uuid) {
            return Err(TradeError::SelfTrade);
        }
        if cfg.is_world_blacklisted(&sender.world) || cfg.is_world_blacklisted(&receiver.world) {
            return Err(TradeError::BlacklistedWorld);
        }
        if cfg.is_gamemode_disallowed(&sender.gamemode)
            || cfg.is_gamemode_disallowed(&receiver.gamemode)
        {
            return Err(TradeError::DisallowedGamemode);
        }
        if cfg.disallow_same_ip_trade
            && let (Some(a), Some(b)) = (&sender.ip, &receiver.ip)
            && !a.is_empty()
            && a == b
        {
            return Err(TradeError::SameIp);
        }
        if cfg.trade_max_distance >= 0.0 {
            if !sender.world.eq_ignore_ascii_case(&receiver.world) {
                return Err(TradeError::TooFar);
            }
            let dx = sender.pos.0 - receiver.pos.0;
            let dy = sender.pos.1 - receiver.pos.1;
            let dz = sender.pos.2 - receiver.pos.2;
            let dist_sq = dx * dx + dy * dy + dz * dz;
            if dist_sq > cfg.trade_max_distance * cfg.trade_max_distance {
                return Err(TradeError::TooFar);
            }
        }
        let g = self.inner.lock();
        if g.player_to_session.contains_key(&PlayerKey::from(sender.uuid))
            || g.player_to_session.contains_key(&PlayerKey::from(receiver.uuid))
        {
            return Err(TradeError::AlreadyInTrade);
        }
        if !ignore_toggle {
            if g.toggled_off.contains(&format_uuid(sender.uuid)) {
                return Err(TradeError::SelfDisabled);
            }
            if g.toggled_off.contains(&format_uuid(receiver.uuid)) {
                return Err(TradeError::NotAccepting);
            }
        }
        Ok(())
    }

    /// Sends a new pending trade request from `sender` to `receiver`.
    pub fn send_request(
        &self,
        cfg: &MainConfig,
        sender: &PlayerCheckCtx,
        receiver: &PlayerCheckCtx,
        now_ms: i64,
    ) -> TradeResult<PendingRequest> {
        self.validate_pair(cfg, sender, receiver, false)?;
        let mut g = self.inner.lock();
        g.requests.retain(|r| r.expires_at_ms > now_ms);
        if g.requests
            .iter()
            .any(|r| uuid_eq(r.sender, sender.uuid) && uuid_eq(r.receiver, receiver.uuid))
        {
            return Err(TradeError::AlreadySent);
        }
        let req = PendingRequest {
            sender: sender.uuid,
            sender_name: sender.name.clone(),
            receiver: receiver.uuid,
            receiver_name: receiver.name.clone(),
            expires_at_ms: now_ms + (cfg.trade_request_expire_seconds as i64) * 1_000,
        };
        g.requests.push(req.clone());
        Ok(req)
    }

    /// Denies and removes a pending trade request from `sender` to `receiver`.
    pub fn deny_request(&self, receiver: Uuid, sender: Uuid, now_ms: i64) -> TradeResult<PendingRequest> {
        let mut g = self.inner.lock();
        g.requests.retain(|r| r.expires_at_ms > now_ms);
        let idx = g
            .requests
            .iter()
            .position(|r| uuid_eq(r.sender, sender) && uuid_eq(r.receiver, receiver))
            .ok_or(TradeError::NoPendingRequest)?;
        Ok(g.requests.remove(idx))
    }

    /// Accepts a pending trade request from `sender` to `receiver` and starts a new atomic session.
    pub fn accept_request(
        &self,
        bundle: &ConfigBundle,
        sender: &PlayerCheckCtx,
        receiver: &PlayerCheckCtx,
        now_ms: i64,
    ) -> TradeResult<TradeSession> {
        {
            let mut g = self.inner.lock();
            g.requests.retain(|r| r.expires_at_ms > now_ms);
            let exists = g
                .requests
                .iter()
                .any(|r| uuid_eq(r.sender, sender.uuid) && uuid_eq(r.receiver, receiver.uuid));
            if !exists {
                return Err(TradeError::NoPendingRequest);
            }
        }
        self.validate_pair(&bundle.config, sender, receiver, false)?;
        let session = self.create_session_unchecked(bundle, sender, receiver, now_ms)?;
        let mut g = self.inner.lock();
        g.requests.retain(|r| {
            !(uuid_eq(r.sender, sender.uuid) && uuid_eq(r.receiver, receiver.uuid))
                && !(uuid_eq(r.sender, receiver.uuid) && uuid_eq(r.receiver, sender.uuid))
        });
        Ok(session)
    }

    /// Force-starts a trade between two players (admin command).
    pub fn force_start(
        &self,
        bundle: &ConfigBundle,
        p1: &PlayerCheckCtx,
        p2: &PlayerCheckCtx,
        now_ms: i64,
    ) -> TradeResult<TradeSession> {
        if uuid_eq(p1.uuid, p2.uuid) {
            return Err(TradeError::SelfTrade);
        }
        self.create_session_unchecked(bundle, p1, p2, now_ms)
    }

    fn create_session_unchecked(
        &self,
        bundle: &ConfigBundle,
        p1: &PlayerCheckCtx,
        p2: &PlayerCheckCtx,
        now_ms: i64,
    ) -> TradeResult<TradeSession> {
        let mut g = self.inner.lock();
        if g.player_to_session.contains_key(&PlayerKey::from(p1.uuid))
            || g.player_to_session.contains_key(&PlayerKey::from(p2.uuid))
        {
            return Err(TradeError::AlreadyInTrade);
        }
        let id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let max_slots = bundle.gui.own_slots.len().min(bundle.gui.partner_slots.len()).max(1);
        let session = TradeSession {
            id,
            side_a: TradeSide::new(p1.uuid, p1.name.clone(), p1.free_inv_slots),
            side_b: TradeSide::new(p2.uuid, p2.name.clone(), p2.free_inv_slots),
            phase: TradePhase::Negotiating,
            max_slots,
            confirm_seconds: bundle.config.trade_confirm_seconds.max(1),
            countdown_started_ms: None,
            created_ms: now_ms,
        };
        g.player_to_session.insert(PlayerKey::from(p1.uuid), id);
        g.player_to_session.insert(PlayerKey::from(p2.uuid), id);
        g.sessions.insert(id, session.clone());
        Ok(session)
    }

    /// Returns a cloned snapshot of `player`'s active trade session.
    #[must_use]
    pub fn session_for(&self, player: Uuid) -> Option<TradeSession> {
        let g = self.inner.lock();
        let id = *g.player_to_session.get(&PlayerKey::from(player))?;
        g.sessions.get(&id).cloned()
    }

    /// Returns a cloned snapshot of session `session_id` if still active.
    #[must_use]
    pub fn session_for_id(&self, session_id: u64) -> Option<TradeSession> {
        self.inner.lock().sessions.get(&session_id).cloned()
    }

    /// Mutates `player`'s active trade session atomically.
    pub fn with_session_mut<R>(
        &self,
        player: Uuid,
        f: impl FnOnce(&mut TradeSession) -> TradeResult<R>,
    ) -> TradeResult<R> {
        let mut g = self.inner.lock();
        let id = *g
            .player_to_session
            .get(&PlayerKey::from(player))
            .ok_or(TradeError::SessionNotFound)?;
        let session = g.sessions.get_mut(&id).ok_or(TradeError::SessionNotFound)?;
        f(session)
    }

    /// Removes and returns expired pending requests so players can be notified.
    pub fn drain_expired_requests(&self, now_ms: i64) -> Vec<PendingRequest> {
        let mut g = self.inner.lock();
        let mut expired = Vec::new();
        g.requests.retain(|r| {
            if r.expires_at_ms <= now_ms {
                expired.push(r.clone());
                false
            } else {
                true
            }
        });
        expired
    }

    /// Aborts `player`'s active trade session (if any) and returns the refund payload.
    pub fn abort_player_trade(&self, player: Uuid, reason: &str) -> Option<TradeRefund> {
        let mut g = self.inner.lock();
        let id = g.player_to_session.remove(&PlayerKey::from(player))?;
        let mut session = g.sessions.remove(&id)?;
        g.player_to_session.remove(&PlayerKey::from(session.side_a.player));
        g.player_to_session.remove(&PlayerKey::from(session.side_b.player));
        session.phase = TradePhase::Aborted;
        Some(session_to_refund(session, reason))
    }

    /// Aborts all active sessions (used on plugin disable) and returns all refund payloads.
    pub fn abort_all(&self, reason: &str) -> Vec<TradeRefund> {
        let mut g = self.inner.lock();
        g.player_to_session.clear();
        g.sessions
            .drain()
            .map(|(_, mut s)| {
                s.phase = TradePhase::Aborted;
                session_to_refund(s, reason)
            })
            .collect()
    }

    /// Advances all active countdowns. Returns `(session_id, remaining_secs)` updates for
    /// ticking sessions and `session_id`s that just reached zero and are ready to commit.
    pub fn tick_all(&self, now_ms: i64) -> (Vec<TradeSession>, Vec<u64>) {
        let mut g = self.inner.lock();
        let mut ticking = Vec::new();
        let mut ready_to_commit = Vec::new();
        for session in g.sessions.values_mut() {
            if matches!(session.phase, TradePhase::Countdown { .. }) {
                let done = session.tick_countdown(now_ms);
                if done {
                    ready_to_commit.push(session.id);
                } else {
                    ticking.push(session.clone());
                }
            }
        }
        (ticking, ready_to_commit)
    }

    /// Atomically validates and settles session `session_id`.
    ///
    /// Guarantees:
    /// - Both players still exist in the session and are reported online.
    /// - Both players' inventories have enough space for incoming items.
    /// - Both players have sufficient balances for all offered currencies.
    /// - Every withdrawal is recorded; if ANY withdrawal or deposit fails, all completed
    ///   withdrawals are immediately refunded and all items are returned to their owners.
    pub fn commit_session(
        &self,
        session_id: u64,
        currencies_cfg: &CurrenciesConfig,
        backend: &dyn CurrencyBackend,
        both_online: bool,
        free_slots_a: usize,
        free_slots_b: usize,
    ) -> Option<CompletionOutcome> {
        let session = {
            let mut g = self.inner.lock();
            let s = g.sessions.remove(&session_id)?;
            g.player_to_session.remove(&PlayerKey::from(s.side_a.player));
            g.player_to_session.remove(&PlayerKey::from(s.side_b.player));
            s
        };

        if !both_online {
            return Some(CompletionOutcome::RolledBack {
                refund: session_to_refund(session, "partner went offline"),
                error: "One of the players went offline before completion.".to_owned(),
            });
        }
        if session.side_b.items.len() > free_slots_a || session.side_a.items.len() > free_slots_b {
            return Some(CompletionOutcome::RolledBack {
                refund: session_to_refund(session, "inventory full"),
                error: "Not enough inventory space to complete the trade.".to_owned(),
            });
        }

        // Phase 1: pre-validate required minimums & balances before touching any wallet.
        let mut precheck_err: Option<(&'static str, String)> = None;
        'precheck: for side in [&session.side_a, &session.side_b] {
            for (cur, &amt) in &side.currencies {
                if amt <= 0.0 || !amt.is_finite() {
                    continue;
                }
                let min_req = currencies_cfg.required_amount(cur);
                if amt + 1e-6 < min_req {
                    precheck_err = Some((
                        "below required currency amount",
                        format!("Offer for {cur} is below required minimum {min_req}."),
                    ));
                    break 'precheck;
                }
                if !backend.has_balance(side.player, cur, amt) {
                    precheck_err = Some((
                        "insufficient funds",
                        format!("{} does not have enough {cur}.", side.name),
                    ));
                    break 'precheck;
                }
            }
        }
        if let Some((reason, error)) = precheck_err {
            return Some(CompletionOutcome::RolledBack {
                refund: session_to_refund(session, reason),
                error,
            });
        }

        // Phase 2: withdraw from both sides while recording exact ledger for rollback.
        let mut withdrawn: Vec<(Uuid, String, String, f64)> = Vec::new();
        let mut transfers: Vec<(Uuid, Uuid, String, f64, f64, f64)> = Vec::new();
        let mut withdraw_err: Option<String> = None;

        'withdraw: for (from, to) in [
            (&session.side_a, &session.side_b),
            (&session.side_b, &session.side_a),
        ] {
            for (cur, &gross) in &from.currencies {
                if gross <= 0.0 || !gross.is_finite() {
                    continue;
                }
                match backend.withdraw(from.player, &from.name, cur, gross) {
                    ChargeOutcome::Ok => {
                        withdrawn.push((from.player, from.name.clone(), cur.clone(), gross));
                        let (after_tax, fee) = currencies_cfg.apply_tax(cur, gross);
                        transfers.push((from.player, to.player, cur.clone(), gross, after_tax, fee));
                    }
                    ChargeOutcome::InsufficientFunds | ChargeOutcome::Unavailable => {
                        rollback_withdrawals(backend, &withdrawn);
                        withdraw_err =
                            Some(format!("Failed to withdraw {gross} {cur} from {}.", from.name));
                        break 'withdraw;
                    }
                }
            }
        }
        if let Some(error) = withdraw_err {
            return Some(CompletionOutcome::RolledBack {
                refund: session_to_refund(session, "currency withdrawal failed"),
                error,
            });
        }

        // Phase 3: deposit net amounts to recipients (rollback all if any deposit fails).
        let mut deposited: Vec<(Uuid, String, String, f64)> = Vec::new();
        let mut deposit_err: Option<String> = None;
        for (from_id, to_id, cur, _gross, after_tax, _fee) in &transfers {
            if *after_tax <= 0.0 {
                continue;
            }
            let to_name = if uuid_eq(*to_id, session.side_a.player) {
                session.side_a.name.clone()
            } else {
                session.side_b.name.clone()
            };
            let _ = from_id;
            match backend.deposit(*to_id, &to_name, cur, *after_tax) {
                ChargeOutcome::Ok => {
                    deposited.push((*to_id, to_name, cur.clone(), *after_tax));
                }
                ChargeOutcome::InsufficientFunds | ChargeOutcome::Unavailable => {
                    // Undo any already-completed deposits by withdrawing them back, then refund
                    // every original withdrawal.
                    for (dep_id, dep_name, dep_cur, dep_amt) in &deposited {
                        let out = backend.withdraw(*dep_id, dep_name, dep_cur, *dep_amt);
                        if out != ChargeOutcome::Ok {
                            soulshale_plugin::error!(
                                "safetrade CRITICAL rollback failure: could not claw back {dep_amt} {dep_cur} from {dep_name} ({}): {out:?} (trade #{})",
                                format_uuid(*dep_id),
                                session.id
                            );
                        }
                    }
                    rollback_withdrawals(backend, &withdrawn);
                    deposit_err = Some(format!("Failed to credit {after_tax} {cur} to {to_name}."));
                    break;
                }
            }
        }
        if let Some(error) = deposit_err {
            return Some(CompletionOutcome::RolledBack {
                refund: session_to_refund(session, "currency deposit failed"),
                error,
            });
        }

        let settlement = TradeSettlement {
            session_id: session.id,
            player_a: session.side_a.player,
            name_a: session.side_a.name,
            items_from_a: session.side_a.items.into_values().collect(),
            player_b: session.side_b.player,
            name_b: session.side_b.name,
            items_from_b: session.side_b.items.into_values().collect(),
            currency_transfers: transfers,
        };
        self.append_history(&settlement);
        Some(CompletionOutcome::Committed(settlement))
    }

    /// Appends a single completed trade record to `trade-history.log`.
    pub fn append_history(&self, s: &TradeSettlement) {
        if let Some(parent) = self.history_path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            soulshale_plugin::warn!(
                "safetrade: failed to create history dir {}: {e}",
                parent.display()
            );
            return;
        }
        let ts = Utc::now().to_rfc3339();
        let a_items: Vec<String> = s
            .items_from_a
            .iter()
            .map(|i| format!("{}x {}", i.count, i.label()))
            .collect();
        let b_items: Vec<String> = s
            .items_from_b
            .iter()
            .map(|i| format!("{}x {}", i.count, i.label()))
            .collect();
        let cur_log: Vec<String> = s
            .currency_transfers
            .iter()
            .map(|(from, _to, cur, gross, net, fee)| {
                let who = if uuid_eq(*from, s.player_a) { &s.name_a } else { &s.name_b };
                format!("{who}:{gross} {cur} (net={net}, fee={fee})")
            })
            .collect();
        let line = format!(
            "[{ts}] Trade #{} | {} ({}) <-> {} ({}) | A->B=[{}] | B->A=[{}] | Currencies=[{}]\n",
            s.session_id,
            s.name_a,
            format_uuid(s.player_a),
            s.name_b,
            format_uuid(s.player_b),
            a_items.join(", "),
            b_items.join(", "),
            cur_log.join(", "),
        );
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.history_path)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(line.as_bytes()) {
                    soulshale_plugin::warn!(
                        "safetrade: failed to write trade #{} to history {}: {e}",
                        s.session_id,
                        self.history_path.display()
                    );
                }
            }
            Err(e) => {
                soulshale_plugin::warn!(
                    "safetrade: failed to open trade history {}: {e}",
                    self.history_path.display()
                );
            }
        }
    }

    /// Returns the history log file path.
    #[must_use]
    pub fn history_path(&self) -> &Path {
        &self.history_path
    }
}

fn rollback_withdrawals(backend: &dyn CurrencyBackend, entries: &[(Uuid, String, String, f64)]) {
    for (uid, name, cur, amt) in entries {
        let out = backend.deposit(*uid, name, cur, *amt);
        if out != ChargeOutcome::Ok {
            soulshale_plugin::error!(
                "safetrade CRITICAL rollback failure: could not refund {amt} {cur} to {name} ({}): {out:?}",
                format_uuid(*uid)
            );
        }
    }
}

fn session_to_refund(s: TradeSession, reason: &str) -> TradeRefund {
    TradeRefund {
        session_id: s.id,
        player_a: s.side_a.player,
        name_a: s.side_a.name,
        items_a: s.side_a.items.into_values().collect(),
        player_b: s.side_b.player,
        name_b: s.side_b.name,
        items_b: s.side_b.items.into_values().collect(),
        reason: reason.to_owned(),
    }
}
