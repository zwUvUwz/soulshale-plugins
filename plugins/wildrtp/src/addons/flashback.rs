//! Flashback countdown & pre-RTP return tracker.

use std::collections::BTreeSet;

use dashmap::DashMap;
use uuid::Uuid as StdUuid;

use crate::addons::config::FlashbackWarning;
use crate::addons::storage::StoredLocation;

/// Active flashback state for a player who recently completed an RTP.
#[derive(Clone, Debug, PartialEq)]
pub struct FlashbackEntry {
    /// Player UUID.
    pub uuid: StdUuid,
    /// Player username at RTP time.
    pub name: String,
    /// Original pre-RTP location to return to.
    pub origin: StoredLocation,
    /// Timestamp (Unix epoch ms) when the RTP occurred.
    pub started_at_ms: i64,
    /// Timestamp (Unix epoch ms) when the flashback expires and triggers return.
    pub expires_at_ms: i64,
    /// Warning thresholds (in seconds left) already sent to the player.
    pub fired_warnings: BTreeSet<u64>,
}

/// Action produced by [`FlashbackManager::poll_tick`] for the host scheduler to execute.
#[derive(Clone, Debug, PartialEq)]
pub enum FlashbackTickAction {
    /// Send a countdown warning message to the player.
    Warn {
        /// Target player UUID.
        uuid: StdUuid,
        /// Remaining seconds.
        remaining_secs: u64,
        /// Configured warning message.
        message: String,
    },
    /// Timer expired — teleport the player back to `origin`.
    Return {
        /// Target player UUID.
        uuid: StdUuid,
        /// Player username.
        name: String,
        /// Original pre-RTP location.
        origin: StoredLocation,
    },
}

/// Concurrent tracker for active Flashback countdown timers.
#[derive(Debug, Default)]
pub struct FlashbackManager {
    entries: DashMap<StdUuid, FlashbackEntry>,
}

impl FlashbackManager {
    /// Creates an empty [`FlashbackManager`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Records (or replaces) an active flashback entry for `uuid`.
    /// If `delay_seconds == 0`, no entry is stored.
    pub fn record(
        &self,
        uuid: StdUuid,
        name: String,
        origin: StoredLocation,
        delay_seconds: u64,
        now_ms: i64,
    ) {
        if delay_seconds == 0 {
            return;
        }
        let duration_ms = i64::try_from(delay_seconds)
            .unwrap_or(i64::MAX / 1_000)
            .saturating_mul(1_000);
        let entry = FlashbackEntry {
            uuid,
            name,
            origin,
            started_at_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(duration_ms),
            fired_warnings: BTreeSet::new(),
        };
        self.entries.insert(uuid, entry);
    }

    /// Removes and returns the player's active flashback entry, if any.
    pub fn take(&self, uuid: StdUuid) -> Option<FlashbackEntry> {
        self.entries.remove(&uuid).map(|(_, v)| v)
    }

    /// Returns a clone of the player's active flashback entry, if any.
    pub fn get(&self, uuid: StdUuid) -> Option<FlashbackEntry> {
        self.entries.get(&uuid).map(|r| r.clone())
    }

    /// Returns remaining countdown seconds for `uuid` at `now_ms`, or `None` if no active flashback.
    pub fn remaining_secs(&self, uuid: StdUuid, now_ms: i64) -> Option<u64> {
        let entry = self.entries.get(&uuid)?;
        let diff_ms = entry.expires_at_ms.saturating_sub(now_ms);
        if diff_ms <= 0 {
            Some(0)
        } else {
            let secs = (diff_ms + 999) / 1_000;
            Some(u64::try_from(secs).unwrap_or(0))
        }
    }

    /// Returns the number of active flashback timers.
    pub fn active_count(&self) -> usize {
        self.entries.len()
    }

    /// Returns UUIDs of all players with active flashback countdowns.
    pub fn active_uuids(&self) -> Vec<StdUuid> {
        self.entries.iter().map(|e| *e.key()).collect()
    }

    /// Evaluates all active entries at `now_ms`, emitting due warnings and expiring entries.
    pub fn poll_tick(&self, warnings: &[FlashbackWarning], now_ms: i64) -> Vec<FlashbackTickAction> {
        let mut actions = Vec::new();
        let mut expired_uuids = Vec::new();

        for mut item in self.entries.iter_mut() {
            let entry = item.value_mut();
            let diff_ms = entry.expires_at_ms.saturating_sub(now_ms);
            if diff_ms <= 0 {
                expired_uuids.push(entry.uuid);
                continue;
            }
            let remaining_secs = u64::try_from((diff_ms + 999) / 1_000).unwrap_or(0);
            for warn in warnings {
                if remaining_secs <= warn.seconds_left
                    && !entry.fired_warnings.contains(&warn.seconds_left)
                {
                    entry.fired_warnings.insert(warn.seconds_left);
                    actions.push(FlashbackTickAction::Warn {
                        uuid: entry.uuid,
                        remaining_secs,
                        message: warn.message.clone(),
                    });
                }
            }
        }

        for uuid in expired_uuids {
            if let Some((_, entry)) = self.entries.remove(&uuid) {
                actions.push(FlashbackTickAction::Return {
                    uuid: entry.uuid,
                    name: entry.name,
                    origin: entry.origin,
                });
            }
        }

        actions
    }
}

/// Formats a compact ActionBar countdown string (`⏱ Flashback: MM:SS — /rtp back`).
pub fn format_actionbar_countdown(remaining_secs: u64) -> String {
    let mins = remaining_secs / 60;
    let secs = remaining_secs % 60;
    format!("&e⏱ Flashback: &f{mins:02}:{secs:02} &8| &7/rtp back")
}
