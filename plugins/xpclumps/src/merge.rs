//! Pure, unit-testable XP orb clumping, capping, duplication guard, and boost math.

use std::collections::{HashSet, VecDeque};

use abi_support::PlayerKey;

/// Snapshot of a single live experience orb considered for merging.
#[derive(Clone, Debug, PartialEq)]
pub struct OrbSnapshot {
    /// Unique entity key of the orb.
    pub id: PlayerKey,
    /// World X coordinate.
    pub x: f64,
    /// World Y coordinate.
    pub y: f64,
    /// World Z coordinate.
    pub z: f64,
    /// Current XP value stored in the orb.
    pub value: i32,
}

impl OrbSnapshot {
    /// Squared Euclidean distance to another orb.
    #[must_use]
    pub fn distance_sq(&self, other: &Self) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        dx * dx + dy * dy + dz * dz
    }
}

/// Parameters controlling a single [`plan_merges`] pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MergeParams {
    /// Merge radius in blocks.
    pub radius: f64,
    /// Minimum XP value required for an orb to participate in merging.
    pub min_xp: i32,
    /// Maximum allowed XP value in any single target orb.
    pub max_orb_value: i32,
}

/// Instruction to absorb `absorbed` orb(s) into `target` orb.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeAction {
    /// Surviving orb ID.
    pub target: PlayerKey,
    /// New XP value to assign to `target`.
    pub new_value: i32,
    /// Orb IDs removed after their XP was transferred to `target`.
    pub absorbed: Vec<PlayerKey>,
    /// Position of the surviving orb (for optional merge animation particles).
    pub x: f64,
    /// Position Y of the surviving orb.
    pub y: f64,
    /// Position Z of the surviving orb.
    pub z: f64,
}

/// Computes a greedy, radius-bounded merge plan for a set of XP orbs.
///
/// Guarantees:
/// - Orbs with `value < params.min_xp` or `value <= 0` are left untouched.
/// - No resulting orb exceeds `params.max_orb_value` (partial overflow leaves the excess orb
///   unmerged so zero XP is ever lost).
/// - Each orb appears at most once across all targets and absorbed lists.
#[must_use]
pub fn plan_merges(orbs: &[OrbSnapshot], params: MergeParams) -> Vec<MergeAction> {
    if orbs.len() < 2 || params.radius <= 0.0 || !params.radius.is_finite() || params.max_orb_value < 1
    {
        return Vec::new();
    }
    let radius_sq = params.radius * params.radius;
    let mut consumed = vec![false; orbs.len()];
    let mut actions = Vec::new();

    for i in 0..orbs.len() {
        if consumed[i] {
            continue;
        }
        let anchor = &orbs[i];
        if anchor.value < params.min_xp || anchor.value <= 0 || anchor.value >= params.max_orb_value
        {
            continue;
        }

        let mut total = i64::from(anchor.value);
        let mut absorbed = Vec::new();

        for (j, cand) in orbs.iter().enumerate().skip(i + 1) {
            if consumed[j] {
                continue;
            }
            if cand.value < params.min_xp || cand.value <= 0 {
                continue;
            }
            if anchor.distance_sq(cand) > radius_sq {
                continue;
            }
            let next_total = total.saturating_add(i64::from(cand.value));
            if next_total > i64::from(params.max_orb_value) {
                continue;
            }
            total = next_total;
            consumed[j] = true;
            absorbed.push(cand.id);
        }

        if !absorbed.is_empty() {
            consumed[i] = true;
            actions.push(MergeAction {
                target: anchor.id,
                new_value: total.clamp(0, i64::from(params.max_orb_value)) as i32,
                absorbed,
                x: anchor.x,
                y: anchor.y,
                z: anchor.z,
            });
        }
    }

    actions
}

/// Applies the configured XP boost multiplier safely, preserving positive amounts.
#[must_use]
pub fn apply_xp_boost(amount: i32, multiplier: f64, enabled: bool) -> i32 {
    if !enabled || amount <= 0 || !multiplier.is_finite() || multiplier <= 0.0 {
        return amount;
    }
    let boosted = (f64::from(amount) * multiplier).round();
    boosted.clamp(1.0, f64::from(i32::MAX)) as i32
}

/// Parses the integer `Value` tag from an entity's SNBT string.
///
/// Handles Minecraft's common SNBT spellings (`Value:5s`, `Value: 12`, `Value:32767s`).
#[must_use]
pub fn parse_snbt_orb_value(snbt: &str) -> Option<i32> {
    let idx = snbt.find("Value:")?;
    let rest = snbt[idx + "Value:".len()..].trim_start();
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    rest[..end].parse::<i32>().ok()
}

/// Builds a minimal SNBT patch string to update an orb's `Value`.
#[must_use]
pub fn format_snbt_orb_value(value: i32) -> String {
    let clamped = value.clamp(0, i32::from(i16::MAX));
    format!("{{Value:{clamped}s}}")
}

/// Maximum orb IDs retained by [`DuplicationGuard`] before FIFO eviction.
pub const MAX_DUP_GUARD_ENTRIES: usize = 8_192;

/// Bounded FIFO anti-duplication guard tracking recently consumed/merged orb IDs.
///
/// Evicts only the oldest entry when full instead of wiping the entire set at once, preventing
/// live orb IDs from suddenly becoming reusable during heavy mob-grinder spikes.
#[derive(Debug, Default)]
pub struct DuplicationGuard {
    seen: HashSet<PlayerKey>,
    order: VecDeque<PlayerKey>,
}

impl DuplicationGuard {
    /// Creates an empty guard.
    #[must_use]
    pub fn new() -> Self {
        Self {
            seen: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    /// Marks an orb ID as consumed/merged. Returns `true` if newly marked, `false` if already seen.
    pub fn mark_consumed(&mut self, id: PlayerKey) -> bool {
        if !self.seen.insert(id) {
            return false;
        }
        self.order.push_back(id);
        while self.order.len() > MAX_DUP_GUARD_ENTRIES {
            if let Some(oldest) = self.order.pop_front() {
                self.seen.remove(&oldest);
            }
        }
        true
    }

    /// Returns `true` if `id` was already consumed/merged.
    #[must_use]
    pub fn is_consumed(&self, id: PlayerKey) -> bool {
        self.seen.contains(&id)
    }

    /// Clears tracked orb IDs.
    pub fn clear(&mut self) {
        self.seen.clear();
        self.order.clear();
    }

    /// Number of currently tracked orb IDs.
    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Returns `true` when no orb IDs are tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dup_guard_fifo_evicts_oldest_and_keeps_newest() {
        let mut guard = DuplicationGuard::new();
        for i in 0..MAX_DUP_GUARD_ENTRIES {
            assert!(guard.mark_consumed(PlayerKey {
                hi: i as u64,
                lo: 1
            }));
        }
        assert_eq!(guard.len(), MAX_DUP_GUARD_ENTRIES);
        let oldest = PlayerKey { hi: 0, lo: 1 };
        let newest = PlayerKey {
            hi: MAX_DUP_GUARD_ENTRIES as u64,
            lo: 1,
        };
        assert!(guard.is_consumed(oldest));
        // Inserting one beyond capacity must evict only the oldest, keeping newest and #1.
        assert!(guard.mark_consumed(newest));
        assert_eq!(guard.len(), MAX_DUP_GUARD_ENTRIES);
        assert!(!guard.is_consumed(oldest));
        assert!(guard.is_consumed(PlayerKey { hi: 1, lo: 1 }));
        assert!(guard.is_consumed(newest));
        // Duplicate insert must return false without evicting.
        assert!(!guard.mark_consumed(newest));
        assert!(guard.is_consumed(PlayerKey { hi: 1, lo: 1 }));
    }
}
