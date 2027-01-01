//! Combat border enforcement preventing combat-tagged players from fleeing into safe claims.

use dashmap::DashMap;
use soulshale_plugin::abi::Uuid;

/// Per-player warning cooldown tracker for combat border pushbacks.
#[derive(Debug, Default)]
pub struct CombatBorderTracker {
    last_warn_ms: DashMap<u128, i64>,
}

impl CombatBorderTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn should_warn(&self, player: Uuid, now_ms: i64, cooldown_ms: u64) -> bool {
        let key = player.to_u128();
        if let Some(prev) = self.last_warn_ms.get(&key)
            && now_ms.saturating_sub(*prev) < cooldown_ms as i64
        {
            return false;
        }
        self.last_warn_ms.insert(key, now_ms);
        true
    }

    pub fn remove_player(&self, player: Uuid) {
        self.last_warn_ms.remove(&player.to_u128());
    }

    pub fn clear(&self) {
        self.last_warn_ms.clear();
    }
}

/// Computes a gentle normalized pushback position from `(to_x, to_z)` back toward `(from_x, from_z)`.
pub fn compute_pushback_target(
    from_x: f64,
    from_z: f64,
    to_x: f64,
    to_z: f64,
    strength: f64,
) -> (f64, f64) {
    let dx = from_x - to_x;
    let dz = from_z - to_z;
    let len = (dx * dx + dz * dz).sqrt();
    if len < 1e-4 {
        return (from_x, from_z);
    }
    let scale = strength.clamp(0.1, 3.0);
    (from_x + (dx / len) * scale, from_z + (dz / len) * scale)
}
