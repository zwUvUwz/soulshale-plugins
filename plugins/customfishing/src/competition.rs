//! Live Fishing Competition manager (`CATCH_AMOUNT`, `TOTAL_SCORE`, `MAX_SIZE`, `TOTAL_SIZE`).

use std::collections::BTreeMap;

use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;

/// Active fishing competition state.
#[derive(Clone, Debug)]
pub struct ActiveCompetition {
    /// Goal mode (`CATCH_AMOUNT`, `TOTAL_SCORE`, `MAX_SIZE`, `TOTAL_SIZE`).
    pub goal: String,
    /// UNIX ms when competition ends.
    pub end_ms: i64,
    /// Per-player `(name, score)`.
    pub scores: BTreeMap<String, (String, f64)>,
}

impl ActiveCompetition {
    /// Returns the current `#1` leader `(uuid, name, score)`.
    #[must_use]
    pub fn leader_entry(&self) -> Option<(Uuid, String, f64)> {
        self.scores
            .iter()
            .max_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .and_then(|(k, (name, score))| {
                if k.len() != 32 {
                    return None;
                }
                let hi = u64::from_str_radix(&k[..16], 16).ok()?;
                let lo = u64::from_str_radix(&k[16..], 16).ok()?;
                Some((Uuid { hi, lo }, name.clone(), *score))
            })
    }

    /// Returns the current `#1` leader `(name, score)`.
    #[must_use]
    pub fn leader(&self) -> (String, f64) {
        self.scores
            .values()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .cloned()
            .unwrap_or_else(|| ("-".to_owned(), 0.0))
    }
}

/// Concurrent competition coordinator.
#[derive(Debug, Default)]
pub struct CompetitionManager {
    active: RwLock<Option<ActiveCompetition>>,
}

impl CompetitionManager {
    /// Starts a new competition. Returns `false` if one is already running.
    pub fn start(&self, goal: &str, duration_secs: u64, now_ms: i64) -> bool {
        let mut guard = self.active.write();
        if guard.is_some() {
            return false;
        }
        *guard = Some(ActiveCompetition {
            goal: goal.to_ascii_uppercase(),
            end_ms: now_ms.saturating_add((duration_secs.max(10) as i64) * 1000),
            scores: BTreeMap::new(),
        });
        true
    }

    /// Stops any active competition, returning its final state.
    pub fn stop(&self) -> Option<ActiveCompetition> {
        self.active.write().take()
    }

    /// Snapshot of active competition.
    #[must_use]
    pub fn snapshot(&self) -> Option<ActiveCompetition> {
        self.active.read().clone()
    }

    /// Records a player's catch into the active competition (if any).
    pub fn record_catch(&self, player: Uuid, player_name: &str, size_cm: f64, price: f64) {
        let key = format!("{:016x}{:016x}", player.hi, player.lo);
        let mut guard = self.active.write();
        let Some(comp) = guard.as_mut() else {
            return;
        };
        let entry = comp
            .scores
            .entry(key)
            .or_insert_with(|| (player_name.to_owned(), 0.0));
        entry.0 = player_name.to_owned();
        match comp.goal.as_str() {
            "MAX_SIZE" => {
                if size_cm > entry.1 {
                    entry.1 = size_cm;
                }
            }
            "TOTAL_SIZE" => entry.1 += size_cm,
            "TOTAL_SCORE" => entry.1 += price.max(1.0),
            _ => entry.1 += 1.0,
        }
    }

    /// Checks whether the active competition has expired and returns it if finished.
    pub fn finish_if_expired(&self, now_ms: i64) -> Option<ActiveCompetition> {
        let expired = self.active.read().as_ref().is_some_and(|c| now_ms >= c.end_ms);
        if expired {
            self.active.write().take()
        } else {
            None
        }
    }
}
