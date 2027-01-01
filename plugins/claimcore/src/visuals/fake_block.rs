//! Fake-block boundary outline visualizer sent exclusively via `PlayerView::blocks`.

use dashmap::DashMap;
use soulshale_plugin::abi::{BlockPos, Uuid};
use soulshale_plugin::{BlockState, PlayerView};

use crate::config::BlockVisualStyle;
use crate::geometry::ClaimBounds;
use crate::geometry::polygon::Point2D;

/// Tracks active fake-block positions shown to each player so they can be cleanly reverted.
#[derive(Debug, Default)]
pub struct FakeBlockVisualizer {
    active_blocks: DashMap<u128, Vec<BlockPos>>,
}

impl FakeBlockVisualizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows the perimeter outline of `bounds` at `base_y` to `player`.
    pub fn show(
        &self,
        player: Uuid,
        bounds: &ClaimBounds,
        base_y: i32,
        style: &BlockVisualStyle,
        max_points: usize,
    ) {
        let Ok(corner_state) = BlockState::parse(&style.corner) else {
            return;
        };
        let Ok(filler_state) = BlockState::parse(&style.filler) else {
            return;
        };
        let samples = sample_border_points(bounds, max_points.clamp(8, 1024));
        let mut changes = Vec::with_capacity(samples.len());
        let mut positions = Vec::with_capacity(samples.len());
        for (pt, is_corner) in samples {
            let pos = BlockPos {
                x: pt.x,
                y: base_y,
                z: pt.z,
            };
            positions.push(pos);
            changes.push((pos, if is_corner { corner_state } else { filler_state }));
        }
        if let Err(err) = PlayerView::of(player).blocks(&changes) {
            soulshale_plugin::debug!("claimcore: fake block show failed: {err}");
        } else {
            self.active_blocks.insert(player.to_u128(), positions);
        }
    }

    /// Clears any previously shown fake blocks for `player` by sending air/no-op refresh?
    /// (Reverts via chunk resend or caller-supplied real block reader; removes tracked list.)
    pub fn clear_tracked(&self, player: Uuid) -> Vec<BlockPos> {
        self.active_blocks
            .remove(&player.to_u128())
            .map(|(_, v)| v)
            .unwrap_or_default()
    }

    pub fn active_count(&self) -> usize {
        self.active_blocks.len()
    }
}

/// Samples perimeter block coordinates along a claim's outer boundary (corners marked `true`).
pub fn sample_border_points(bounds: &ClaimBounds, max_points: usize) -> Vec<(Point2D, bool)> {
    let ring = bounds.to_bluemap_ring();
    if ring.len() < 3 {
        return Vec::new();
    }
    let mut pts: Vec<(Point2D, bool)> = Vec::new();
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        let x1 = a[0].round() as i32;
        let z1 = a[1].round() as i32;
        let x2 = b[0].round() as i32;
        let z2 = b[1].round() as i32;
        // Shift outer corner max edges inward by 1 so blocks align tightly on claim border.
        let dx = (x2 - x1).signum();
        let dz = (z2 - z1).signum();
        let len = (x2 - x1).abs().max((z2 - z1).abs());
        let step = ((len as f64) / 8.0).ceil().max(1.0) as i32;
        pts.push((Point2D::new(x1, z1), true));
        let mut s = step;
        while s < len && pts.len() < max_points {
            pts.push((Point2D::new(x1 + dx * s, z1 + dz * s), false));
            s += step;
        }
        if pts.len() >= max_points {
            break;
        }
    }
    pts.truncate(max_points);
    pts
}
