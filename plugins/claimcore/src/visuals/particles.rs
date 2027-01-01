//! Bedrock-friendly particle wall visualizer with radius, wall-height, and max-particle caps.

use soulshale_plugin::abi::{Uuid, Vec3};
use soulshale_plugin::Player;

use crate::config::VisualsConfig;
use crate::geometry::ClaimBounds;
use crate::visuals::fake_block::sample_border_points;

/// Spawns boundary wall particles visible to both Java and Bedrock PE clients.
pub fn spawn_claim_particles(
    player: Uuid,
    bounds: &ClaimBounds,
    player_pos: Vec3,
    cfg: &VisualsConfig,
) {
    let radius_sq = f64::from(cfg.radius.max(8)).powi(2);
    let max_per_layer = (cfg.max_particles / cfg.wall_height.max(1) as usize).max(16);
    let samples = sample_border_points(bounds, max_per_layer);
    let p = Player::new(player);
    let mut sent = 0usize;
    let base_y = player_pos.y.floor();
    let heights = cfg.wall_height.clamp(1, 6);

    for (pt, is_corner) in samples {
        let fx = f64::from(pt.x) + 0.5;
        let fz = f64::from(pt.z) + 0.5;
        let dx = fx - player_pos.x;
        let dz = fz - player_pos.z;
        if dx * dx + dz * dz > radius_sq {
            continue;
        }
        for dy in 0..heights {
            if sent >= cfg.max_particles {
                return;
            }
            let pos = Vec3 {
                x: fx,
                y: base_y + f64::from(dy) + 0.3,
                z: fz,
            };
            let particle = if is_corner {
                "minecraft:happy_villager"
            } else {
                &cfg.particle_type
            };
            let _ = p.particles(
                particle,
                pos,
                Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                0.0,
                1,
            );
            sent += 1;
        }
    }
}
