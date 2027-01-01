//! Boundary violation burst deduplication ported from GP3D v20 (`BoundaryViolationAlerts`).

use dashmap::DashMap;

use crate::model::ClaimId;

#[derive(Clone, Copy, Debug)]
struct AlertBucket {
    claim_id: ClaimId,
    x: i32,
    y: i32,
    z: i32,
    last_ms: i64,
}

/// Deduplicates repeated piston/fluid/fire/explosion boundary violation alerts per world & kind.
#[derive(Debug, Default)]
pub struct BoundaryViolationAlerts {
    buckets: DashMap<String, Vec<AlertBucket>>,
}

impl BoundaryViolationAlerts {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` if this violation should emit a fresh alert (not suppressed by burst window).
    #[allow(clippy::too_many_arguments)]
    pub fn should_alert(
        &self,
        world: &str,
        kind: &str,
        claim_id: ClaimId,
        x: i32,
        y: i32,
        z: i32,
        now_ms: i64,
        window_ms: u64,
        same_claim_radius: i32,
        cross_claim_radius: i32,
    ) -> bool {
        let key = format!("{}:{}", world.to_ascii_lowercase(), kind.to_ascii_lowercase());
        let win = window_ms as i64;
        let same_r = i64::from(same_claim_radius.max(0));
        let cross_r = i64::from(cross_claim_radius.max(0));

        let mut list = self.buckets.entry(key).or_default();
        list.retain(|b| now_ms.saturating_sub(b.last_ms) < win);

        for b in list.iter_mut() {
            let dx = (i64::from(b.x) - i64::from(x)).abs();
            let dy = (i64::from(b.y) - i64::from(y)).abs();
            let dz = (i64::from(b.z) - i64::from(z)).abs();
            let dist_max = dx.max(dy).max(dz);
            let r = if b.claim_id == claim_id {
                same_r
            } else {
                cross_r
            };
            if dist_max <= r {
                b.last_ms = now_ms;
                return false;
            }
        }

        if list.len() > 256 {
            list.drain(0..64);
        }
        list.push(AlertBucket {
            claim_id,
            x,
            y,
            z,
            last_ms: now_ms,
        });
        true
    }

    pub fn clear(&self) {
        self.buckets.clear();
    }
}
