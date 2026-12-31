//! Online authentication session tracking, IP normalization, auto-relogin, and pre-auth helpers.

use std::time::{SystemTime, UNIX_EPOCH};

use dashmap::DashMap;
use uuid::Uuid as StdUuid;

use crate::bedrock::PendingBedrockForm;
use crate::config::SparkLoginConfig;
use crate::dialog::{PendingConfigure, PendingDialogScreen};
use crate::storage::AccountRecord;

/// Current epoch timestamp in milliseconds.
pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Normalizes a Minecraft client socket address (`127.0.0.1:54321`, `/127.0.0.1:54321`, `[::1]:54321`)
/// into a canonical IP address string (`127.0.0.1` or `::1`).
pub fn normalize_ip(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return "unknown".to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ip, _)) = rest.split_once(']') {
            return ip.to_owned();
        }
        return rest.to_owned();
    }
    // IPv4 with port (single ':')
    if trimmed.matches(':').count() == 1
        && let Some((ip, _port)) = trimmed.split_once(':')
    {
        return ip.to_owned();
    }
    trimmed.to_owned()
}

/// Evaluates whether `command_line` (without or with leading `/`) is allowed before authentication.
pub fn is_command_allowed_pre_auth(command_line: &str, allowed_commands: &[String]) -> bool {
    let trimmed = command_line.trim().trim_start_matches('/');
    let Some(first_token) = trimmed.split_whitespace().next() else {
        return false;
    };
    let lower = first_token.to_ascii_lowercase();
    let base = lower
        .rsplit_once(':')
        .map_or(lower.as_str(), |(_, cmd)| cmd);
    allowed_commands.iter().any(|allowed| allowed == base)
}

/// Evaluates whether an existing account qualifies for automatic session restoration.
pub fn can_auto_relogin(
    account: &AccountRecord,
    current_ip: &str,
    config: &SparkLoginConfig,
    plugin_boot_ms: i64,
    now_ms: i64,
) -> bool {
    if !config.session.enabled || account.requires_registration {
        return false;
    }
    if account.session_token.as_deref().is_none_or(str::is_empty) {
        return false;
    }
    let Some(session_last) = account.session_last else {
        return false;
    };
    if now_ms < session_last {
        return false;
    }
    if !config.session.persistent && session_last < plugin_boot_ms {
        return false;
    }
    let ttl_ms = i64::try_from(config.session.duration_hours)
        .unwrap_or(i64::MAX)
        .saturating_mul(3_600_000);
    if ttl_ms <= 0 || (now_ms - session_last) > ttl_ms {
        return false;
    }
    if config.security.require_login_on_ip_change {
        match account.last_login_ip.as_deref() {
            Some(last_ip) if !last_ip.is_empty() && last_ip == current_ip => {}
            _ => return false,
        }
    }
    true
}

/// Authentication phase of an online player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthStatus {
    /// Player is connected but has not yet completed `/login` or `/register`.
    Unauthenticated {
        /// Whether an account already exists in SQLite (`true` -> `/login`, `false` -> `/register`).
        registered: bool,
        /// Whether the account was reset by an admin and must pick a new password.
        requires_reset: bool,
        /// Timestamp (ms) when the player entered the unauthenticated gate.
        joined_at_ms: i64,
        /// Timestamp (ms) when the last reminder was sent.
        last_reminder_ms: i64,
        /// Number of consecutive failed password attempts.
        failed_attempts: u32,
        /// Timestamp (ms) of the last failed password attempt (for brute-force throttling).
        last_attempt_ms: i64,
    },
    /// Player successfully authenticated or restored a valid session.
    Authenticated {
        /// Active session token if sessions are enabled.
        session_token: Option<String>,
        /// Timestamp (ms) when authentication completed.
        authenticated_at_ms: i64,
    },
}

/// Runtime entry for an online player tracked by `AuthGate`.
#[derive(Clone, Debug)]
pub struct PlayerAuthState {
    /// Player username.
    pub username: String,
    /// Normalized client IP address.
    pub ip: String,
    /// Current authentication phase.
    pub status: AuthStatus,
}

/// Action produced by a periodic timeout/reminder sweep for one unauthenticated player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TickAction {
    /// Kick the player because `login_timeout_seconds` elapsed.
    TimeoutKick {
        /// Player UUID.
        uuid: StdUuid,
        /// Configured timeout in seconds.
        timeout_seconds: u64,
    },
    /// Send a periodic authentication reminder.
    Remind {
        /// Player UUID.
        uuid: StdUuid,
        /// Player username.
        username: String,
        /// Whether player already has a registered account.
        registered: bool,
        /// Whether account was reset by admin.
        requires_reset: bool,
        /// Remaining seconds before timeout (0 if timeout is disabled).
        remaining_seconds: u64,
    },
}

/// Concurrent manager for online player authentication states and pending login IPs.
#[derive(Debug)]
pub struct SessionManager {
    plugin_boot_ms: i64,
    pending_ips: DashMap<StdUuid, String>,
    states: DashMap<StdUuid, PlayerAuthState>,
    pending_configure: DashMap<u64, PendingConfigure>,
    pending_bedrock_forms: DashMap<u32, PendingBedrockForm>,
    post_join_notices: DashMap<StdUuid, &'static str>,
    /// Persistent brute-force lockout counters keyed by `(ip, lowercase_username)`.
    /// Survives disconnects so reconnects cannot bypass `max_login_attempts` / cooldown.
    login_failures: DashMap<(String, String), (u32, i64)>,
}

impl SessionManager {
    /// Creates a new `SessionManager` stamped with the current boot timestamp.
    pub fn new() -> Self {
        Self::with_boot_time(now_epoch_ms())
    }

    /// Creates a new `SessionManager` with an explicit boot timestamp (for deterministic tests).
    pub fn with_boot_time(plugin_boot_ms: i64) -> Self {
        Self {
            plugin_boot_ms,
            pending_ips: DashMap::new(),
            states: DashMap::new(),
            pending_configure: DashMap::new(),
            pending_bedrock_forms: DashMap::new(),
            post_join_notices: DashMap::new(),
            login_failures: DashMap::new(),
        }
    }

    fn failure_key(ip: &str, username: &str) -> (String, String) {
        (ip.trim().to_ascii_lowercase(), username.trim().to_ascii_lowercase())
    }

    /// Checks whether `(ip, username)` is currently in a reconnect-persistent brute-force cooldown.
    pub fn is_pair_in_cooldown(&self, ip: &str, username: &str, delay_ms: u64, now_ms: i64) -> bool {
        if delay_ms == 0 {
            return false;
        }
        let key = Self::failure_key(ip, username);
        let Some(entry) = self.login_failures.get(&key) else {
            return false;
        };
        let last_ms = entry.1;
        last_ms > 0
            && now_ms >= last_ms
            && (now_ms - last_ms) < i64::try_from(delay_ms).unwrap_or(i64::MAX)
    }

    /// Records a failed attempt for `(ip, username)` (persists across disconnects).
    pub fn record_pair_failure(&self, ip: &str, username: &str, now_ms: i64) -> u32 {
        // Bound map growth by pruning entries older than 1 hour.
        if self.login_failures.len() > 4096 {
            self.login_failures
                .retain(|_, (_, ts)| now_ms.saturating_sub(*ts) < 3_600_000);
        }
        let key = Self::failure_key(ip, username);
        let mut entry = self.login_failures.entry(key).or_insert((0, 0));
        if entry.1 > 0 && now_ms.saturating_sub(entry.1) >= 600_000 {
            entry.0 = 0;
        }
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now_ms;
        entry.0
    }

    /// Clears persisted brute-force failures for `(ip, username)` on successful login.
    pub fn clear_pair_failures(&self, ip: &str, username: &str) {
        let key = Self::failure_key(ip, username);
        self.login_failures.remove(&key);
    }

    /// Evicts stale `pending_ips` entries when map grows unexpectedly large.
    pub fn cap_pending_ips(&self) {
        if self.pending_ips.len() > 2048 {
            self.pending_ips.clear();
        }
    }

    /// Records a pre-join Configuration-phase dialog session keyed by `connection`.
    pub fn insert_pending_configure(&self, pending: PendingConfigure) {
        self.pending_configure.insert(pending.connection, pending);
    }

    /// Number of active pre-join Configuration-phase dialog sessions.
    pub fn pending_configure_len(&self) -> usize {
        self.pending_configure.len()
    }

    /// Returns a cloned snapshot of the active Configuration-phase session for `connection`.
    pub fn get_pending_configure(&self, connection: u64) -> Option<PendingConfigure> {
        self.pending_configure.get(&connection).map(|e| e.value().clone())
    }

    /// Removes and returns the Configuration-phase session for `connection`, if any.
    pub fn remove_pending_configure(&self, connection: u64) -> Option<PendingConfigure> {
        self.pending_configure.remove(&connection).map(|(_, v)| v)
    }

    /// Updates the displayed dialog screen for `connection`.
    pub fn set_pending_screen(&self, connection: u64, screen: PendingDialogScreen) {
        if let Some(mut entry) = self.pending_configure.get_mut(&connection) {
            entry.screen = screen;
        }
    }

    /// Marks `connection` busy while hashing/verifying or sleeping during brute-force delay.
    /// Returns `false` if already busy or no longer pending.
    pub fn try_mark_pending_busy(&self, connection: u64) -> bool {
        let Some(mut entry) = self.pending_configure.get_mut(&connection) else {
            return false;
        };
        if entry.busy {
            return false;
        }
        entry.busy = true;
        true
    }

    /// Clears the busy flag for `connection` so another dialog submission can run.
    pub fn clear_pending_busy(&self, connection: u64) {
        if let Some(mut entry) = self.pending_configure.get_mut(&connection) {
            entry.busy = false;
        }
    }

    /// Increments the failed login attempt counter for `connection` and returns the new count.
    pub fn record_pending_attempt(&self, connection: u64, now_ms: i64) -> u32 {
        if let Some(mut entry) = self.pending_configure.get_mut(&connection) {
            entry.attempts = entry.attempts.saturating_add(1);
            entry.last_attempt_ms = now_ms;
            return entry.attempts;
        }
        1
    }

    /// Drains all active Configuration-phase sessions (used on plugin disable/reload).
    pub fn drain_pending_configure(&self) -> Vec<PendingConfigure> {
        let keys: Vec<u64> = self.pending_configure.iter().map(|e| *e.key()).collect();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, v)) = self.pending_configure.remove(&key) {
                out.push(v);
            }
        }
        out
    }

    /// Drains pending Configuration-phase sessions older than `timeout_ms`.
    pub fn drain_expired_pending_configure(
        &self,
        now_ms: i64,
        timeout_ms: i64,
    ) -> Vec<PendingConfigure> {
        let expired_keys: Vec<u64> = self
            .pending_configure
            .iter()
            .filter(|e| now_ms.saturating_sub(e.value().started_at_ms) >= timeout_ms)
            .map(|e| *e.key())
            .collect();
        let mut out = Vec::with_capacity(expired_keys.len());
        for key in expired_keys {
            if let Some((_, v)) = self.pending_configure.remove(&key) {
                out.push(v);
            }
        }
        out
    }

    /// Removes any pending Configuration-phase sessions matching `uuid` (e.g. admin unregister/reset).
    pub fn take_pending_configure_by_uuid(&self, uuid: StdUuid) -> Vec<PendingConfigure> {
        let keys: Vec<u64> = self
            .pending_configure
            .iter()
            .filter(|e| e.value().uuid == uuid)
            .map(|e| *e.key())
            .collect();
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((_, v)) = self.pending_configure.remove(&key) {
                out.push(v);
            }
        }
        out
    }

    /// Queues a locale key to send right after `PLAYER_JOIN` completes (e.g. `login.status.success`).
    pub fn queue_post_join_notice(&self, uuid: StdUuid, locale_key: &'static str) {
        self.post_join_notices.insert(uuid, locale_key);
    }

    /// Consumes a queued post-join locale notice key for `uuid`.
    pub fn take_post_join_notice(&self, uuid: StdUuid) -> Option<&'static str> {
        self.post_join_notices.remove(&uuid).map(|(_, key)| key)
    }

    /// Returns the plugin boot timestamp in epoch milliseconds.
    pub fn plugin_boot_ms(&self) -> i64 {
        self.plugin_boot_ms
    }

    /// Stores a player's normalized IP captured during `PlayerLogin`.
    pub fn remember_login_ip(&self, uuid: StdUuid, raw_address: &str) {
        self.cap_pending_ips();
        self.pending_ips.insert(uuid, normalize_ip(raw_address));
    }

    /// Consumes the previously captured login IP for `uuid`, if any.
    pub fn take_login_ip(&self, uuid: StdUuid) -> Option<String> {
        self.pending_ips.remove(&uuid).map(|(_, ip)| ip)
    }

    /// Marks `uuid` as unauthenticated and frozen until `/login` or `/register` succeeds.
    pub fn mark_unauthenticated(
        &self,
        uuid: StdUuid,
        username: String,
        ip: String,
        registered: bool,
        requires_reset: bool,
        now_ms: i64,
    ) {
        self.states.insert(
            uuid,
            PlayerAuthState {
                username,
                ip,
                status: AuthStatus::Unauthenticated {
                    registered,
                    requires_reset,
                    joined_at_ms: now_ms,
                    last_reminder_ms: now_ms,
                    failed_attempts: 0,
                    last_attempt_ms: 0,
                },
            },
        );
    }

    /// Marks `uuid` as authenticated and releases all pre-auth restrictions.
    pub fn mark_authenticated(
        &self,
        uuid: StdUuid,
        username: String,
        ip: String,
        session_token: Option<String>,
        now_ms: i64,
    ) {
        self.states.insert(
            uuid,
            PlayerAuthState {
                username,
                ip,
                status: AuthStatus::Authenticated {
                    session_token,
                    authenticated_at_ms: now_ms,
                },
            },
        );
    }

    /// Records an active native Bedrock auth form keyed by `form_id`.
    pub fn insert_pending_bedrock_form(&self, pending: PendingBedrockForm) {
        // Drop any stale prior form entries belonging to the same player.
        self.remove_pending_bedrock_forms_for_player(pending.uuid);
        self.pending_bedrock_forms.insert(pending.form_id, pending);
    }

    /// Returns a cloned snapshot of the active Bedrock auth form for `form_id`.
    pub fn get_pending_bedrock_form(&self, form_id: u32) -> Option<PendingBedrockForm> {
        self.pending_bedrock_forms
            .get(&form_id)
            .map(|e| e.value().clone())
    }

    /// Removes and returns the tracked Bedrock auth form for `form_id`.
    pub fn remove_pending_bedrock_form(&self, form_id: u32) -> Option<PendingBedrockForm> {
        self.pending_bedrock_forms.remove(&form_id).map(|(_, v)| v)
    }

    /// Marks a Bedrock auth form busy while an off-thread worker verifies/hashes it.
    pub fn try_mark_bedrock_form_busy(&self, form_id: u32) -> bool {
        let Some(mut entry) = self.pending_bedrock_forms.get_mut(&form_id) else {
            return false;
        };
        if entry.busy {
            return false;
        }
        entry.busy = true;
        true
    }

    /// Removes all tracked Bedrock auth forms belonging to `uuid`.
    pub fn remove_pending_bedrock_forms_for_player(&self, uuid: StdUuid) {
        let keys: Vec<u32> = self
            .pending_bedrock_forms
            .iter()
            .filter(|e| e.value().uuid == uuid)
            .map(|e| *e.key())
            .collect();
        for key in keys {
            self.pending_bedrock_forms.remove(&key);
        }
    }

    /// Removes a player's runtime session state (on disconnect or timeout kick).
    pub fn remove(&self, uuid: StdUuid) {
        self.pending_ips.remove(&uuid);
        self.states.remove(&uuid);
        self.post_join_notices.remove(&uuid);
        self.remove_pending_bedrock_forms_for_player(uuid);
    }

    /// Returns a cloned snapshot of `uuid`'s runtime auth state, if online/tracked.
    pub fn get(&self, uuid: StdUuid) -> Option<PlayerAuthState> {
        self.states.get(&uuid).map(|entry| entry.value().clone())
    }

    /// Returns `true` if `uuid` is currently online and authenticated.
    pub fn is_authenticated(&self, uuid: StdUuid) -> bool {
        self.states
            .get(&uuid)
            .is_some_and(|s| matches!(s.status, AuthStatus::Authenticated { .. }))
    }

    /// Returns `true` if `uuid` is a tracked online player currently awaiting authentication.
    ///
    /// Non-player entities (mobs, armor stands) are not in `states`, so this returns `false`
    /// for them immediately.
    pub fn is_frozen(&self, uuid: StdUuid) -> bool {
        self.states
            .get(&uuid)
            .is_some_and(|s| matches!(s.status, AuthStatus::Unauthenticated { .. }))
    }

    /// Returns the number of currently authenticated online players.
    pub fn authenticated_count(&self) -> usize {
        self.states
            .iter()
            .filter(|e| matches!(e.value().status, AuthStatus::Authenticated { .. }))
            .count()
    }

    /// Finds an online tracked player UUID by case-insensitive username.
    pub fn find_online_uuid_by_name(&self, username: &str) -> Option<StdUuid> {
        self.states
            .iter()
            .find(|e| e.value().username.eq_ignore_ascii_case(username))
            .map(|e| *e.key())
    }

    /// Checks whether a player is still in the brute-force delay window.
    pub fn is_in_cooldown(&self, uuid: StdUuid, delay_ms: u64, now_ms: i64) -> bool {
        if delay_ms == 0 {
            return false;
        }
        let Some(entry) = self.states.get(&uuid) else {
            return false;
        };
        if let AuthStatus::Unauthenticated {
            last_attempt_ms, ..
        } = entry.status
        {
            last_attempt_ms > 0
                && now_ms >= last_attempt_ms
                && (now_ms - last_attempt_ms) < i64::try_from(delay_ms).unwrap_or(i64::MAX)
        } else {
            false
        }
    }

    /// Records a failed login attempt and returns `(new_attempt_count, exceeded_max)`.
    pub fn record_failed_attempt(
        &self,
        uuid: StdUuid,
        max_attempts: u32,
        now_ms: i64,
    ) -> (u32, bool) {
        if let Some(mut entry) = self.states.get_mut(&uuid)
            && let AuthStatus::Unauthenticated {
                ref mut failed_attempts,
                ref mut last_attempt_ms,
                ..
            } = entry.status
        {
            *failed_attempts = failed_attempts.saturating_add(1);
            *last_attempt_ms = now_ms;
            let attempts = *failed_attempts;
            return (attempts, attempts >= max_attempts);
        }
        (1, 1 >= max_attempts)
    }

    /// Sweeps all unauthenticated players to determine timeout kicks and periodic reminders.
    pub fn collect_tick_actions(&self, config: &SparkLoginConfig, now_ms: i64) -> Vec<TickAction> {
        let timeout_secs = config.security.login_timeout_seconds;
        let timeout_ms = i64::try_from(timeout_secs)
            .unwrap_or(i64::MAX)
            .saturating_mul(1000);
        let reminder_ms = i64::try_from(config.security.reminder_interval_seconds)
            .unwrap_or(5)
            .saturating_mul(1000);

        let mut actions = Vec::new();
        for mut entry in self.states.iter_mut() {
            let uuid = *entry.key();
            let username = entry.username.clone();
            if let AuthStatus::Unauthenticated {
                registered,
                requires_reset,
                joined_at_ms,
                ref mut last_reminder_ms,
                ..
            } = entry.status
            {
                let elapsed_ms = now_ms.saturating_sub(joined_at_ms).max(0);
                if timeout_secs > 0 && elapsed_ms >= timeout_ms {
                    actions.push(TickAction::TimeoutKick {
                        uuid,
                        timeout_seconds: timeout_secs,
                    });
                } else if now_ms.saturating_sub(*last_reminder_ms) >= reminder_ms {
                    *last_reminder_ms = now_ms;
                    let remaining_seconds = if timeout_secs > 0 {
                        let rem_ms = timeout_ms.saturating_sub(elapsed_ms).max(0);
                        u64::try_from((rem_ms + 999) / 1000).unwrap_or(0)
                    } else {
                        0
                    };
                    actions.push(TickAction::Remind {
                        uuid,
                        username,
                        registered,
                        requires_reset,
                        remaining_seconds,
                    });
                }
            }
        }
        actions
    }
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}
