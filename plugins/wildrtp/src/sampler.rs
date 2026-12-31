//! Pure safe-location geometry sampler, block blacklist matcher, Y-column scanner, and effect normalizers.
//!
//! Decoupled from Soulshale host handles so every rule can be verified deterministically in unit tests.

use std::f64::consts::TAU;

use rand::Rng;

use crate::config::{ResolvedWorldParams, RtpShape, RtpWorldType};

/// World border bounds used when `UseWorldBorder: true`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldBorderBounds {
    /// World border center X.
    pub center_x: f64,
    /// World border center Z.
    pub center_z: f64,
    /// World border full diameter in blocks.
    pub diameter: f64,
}

/// Effective sampling geometry after optional world-border adjustment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveBounds {
    /// Center X coordinate.
    pub center_x: i32,
    /// Center Z coordinate.
    pub center_z: i32,
    /// Minimum sampling radius (>= 0).
    pub min_radius: i32,
    /// Maximum sampling radius (> min_radius).
    pub max_radius: i32,
    /// Sampling shape.
    pub shape: RtpShape,
    /// Minimum Y scan bound.
    pub min_y: i32,
    /// Maximum Y scan bound.
    pub max_y: i32,
    /// Terrain scan mode (`Normal` vs `Nether`).
    pub world_type: RtpWorldType,
}

impl EffectiveBounds {
    /// Computes clamped sampling geometry from resolved world config and optional live world border.
    pub fn from_params(
        params: &ResolvedWorldParams,
        border: Option<WorldBorderBounds>,
        world_min_y: i32,
        world_max_y: i32,
    ) -> Self {
        let mut center_x = params.center_x;
        let mut center_z = params.center_z;
        let mut max_radius = params.max_radius.max(1);
        let mut min_radius = params.min_radius.max(0);

        if params.use_world_border
            && let Some(b) = border
            && b.diameter.is_finite()
            && b.diameter > 4.0
        {
            center_x = b.center_x.round() as i32;
            center_z = b.center_z.round() as i32;
            let border_half = ((b.diameter / 2.0) - 2.0).floor().max(1.0) as i32;
            max_radius = border_half;
        } else if let Some(b) = border
            && b.diameter.is_finite()
            && b.diameter > 4.0
        {
            // Respect border ceiling even when UseWorldBorder is false if border is smaller.
            let border_half = ((b.diameter / 2.0) - 2.0).floor().max(1.0) as i32;
            if max_radius > border_half && center_x == b.center_x.round() as i32 && center_z == b.center_z.round() as i32 {
                max_radius = border_half;
            }
        }

        if min_radius >= max_radius {
            min_radius = (max_radius - 1).max(0);
        }

        let eff_min_y = params.min_y.max(world_min_y);
        let eff_max_y = params.max_y.min(world_max_y).max(eff_min_y + 2);

        Self {
            center_x,
            center_z,
            min_radius,
            max_radius,
            shape: params.shape,
            min_y: eff_min_y,
            max_y: eff_max_y,
            world_type: params.world_type,
        }
    }
}

/// Samples a random `(x, z)` block coordinate strictly obeying `bounds.shape`, `min_radius`, and `max_radius`.
pub fn sample_xz<R: Rng + ?Sized>(bounds: EffectiveBounds, rng: &mut R) -> (i32, i32) {
    let min_r = bounds.min_radius.max(0);
    let max_r = bounds.max_radius.max(min_r + 1);

    match bounds.shape {
        RtpShape::Square => {
            // Rejection sampling on the square annulus is O(1) unless min_r is very close to max_r,
            // with deterministic perimeter fallback.
            for _ in 0..32 {
                let dx = rng.random_range(-max_r..=max_r);
                let dz = rng.random_range(-max_r..=max_r);
                let chebyshev = dx.abs().max(dz.abs());
                if chebyshev >= min_r && chebyshev <= max_r {
                    return (
                        bounds.center_x.saturating_add(dx),
                        bounds.center_z.saturating_add(dz),
                    );
                }
            }
            // Exact fallback: pick a ring radius r in [min_r, max_r] and place on one of 4 sides.
            let r = rng.random_range(min_r..=max_r);
            let offset = rng.random_range(-r..=r);
            let (dx, dz) = match rng.random_range(0u8..4) {
                0 => (r, offset),
                1 => (-r, offset),
                2 => (offset, r),
                _ => (offset, -r),
            };
            (
                bounds.center_x.saturating_add(dx),
                bounds.center_z.saturating_add(dz),
            )
        }
        RtpShape::Circle => {
            let min_f = f64::from(min_r);
            let max_f = f64::from(max_r);
            let min_sq = min_f * min_f;
            let max_sq = max_f * max_f;

            for _ in 0..32 {
                let u: f64 = rng.random_range(0.0..1.0);
                let theta: f64 = rng.random_range(0.0..TAU);
                let r = (u * (max_sq - min_sq) + min_sq).sqrt();
                let dx = (r * theta.cos()).round() as i32;
                let dz = (r * theta.sin()).round() as i32;
                let dist_sq = i64::from(dx) * i64::from(dx) + i64::from(dz) * i64::from(dz);
                let min_i64_sq = i64::from(min_r) * i64::from(min_r);
                let max_i64_sq = i64::from(max_r) * i64::from(max_r);
                if dist_sq >= min_i64_sq && dist_sq <= max_i64_sq {
                    return (
                        bounds.center_x.saturating_add(dx),
                        bounds.center_z.saturating_add(dz),
                    );
                }
            }
            // Exact axis-aligned fallback guaranteed within [min_r, max_r].
            let r = rng.random_range(min_r..=max_r);
            let (dx, dz) = match rng.random_range(0u8..4) {
                0 => (r, 0),
                1 => (-r, 0),
                2 => (0, r),
                _ => (0, -r),
            };
            (
                bounds.center_x.saturating_add(dx),
                bounds.center_z.saturating_add(dz),
            )
        }
    }
}

/// Normalizes a Minecraft block or biome key by stripping `minecraft:` and lowercasing.
pub fn strip_minecraft_prefix(id: &str) -> String {
    let trimmed = id.trim();
    let without_props = trimmed.split('[').next().unwrap_or(trimmed);
    without_props
        .strip_prefix("minecraft:")
        .unwrap_or(without_props)
        .to_ascii_lowercase()
}

/// Evaluates whether a block type is passable air suitable for a player's feet/head space.
pub fn is_air_block(block_id: &str) -> bool {
    matches!(
        strip_minecraft_prefix(block_id).as_str(),
        "air" | "cave_air" | "void_air"
    )
}

/// Evaluates whether a block is inherently hazardous fluid/void that must never be stood on.
pub fn is_fluid_or_hazard(block_id: &str) -> bool {
    matches!(
        strip_minecraft_prefix(block_id).as_str(),
        "water"
            | "flowing_water"
            | "stationary_water"
            | "lava"
            | "flowing_lava"
            | "stationary_lava"
            | "fire"
            | "soul_fire"
            | "magma_block"
            | "powder_snow"
            | "sweet_berry_bush"
            | "wither_rose"
            | "cactus"
            | "campfire"
            | "soul_campfire"
            | "pointed_dripstone"
            | "cobweb"
            | "kelp"
            | "kelp_plant"
            | "seagrass"
            | "tall_seagrass"
            | "bubble_column"
    )
}

/// Compiled blacklist matcher supporting both modern 1.21 material IDs and legacy BetterRTP names.
#[derive(Clone, Debug)]
pub struct BlacklistMatcher {
    exact: Vec<String>,
    block_all_leaves: bool,
}

impl BlacklistMatcher {
    /// Builds a matcher from `config.yml` `BlacklistedBlocks`.
    pub fn new(entries: &[String]) -> Self {
        let mut exact = Vec::with_capacity(entries.len());
        let mut block_all_leaves = false;

        for raw in entries {
            let norm = strip_minecraft_prefix(raw);
            match norm.as_str() {
                "stationary_water" | "flowing_water" => exact.push("water".to_owned()),
                "stationary_lava" | "flowing_lava" => exact.push("lava".to_owned()),
                "leaves" | "leaves_2" => block_all_leaves = true,
                _ => {}
            }
            exact.push(norm);
        }

        Self {
            exact,
            block_all_leaves,
        }
    }

    /// Returns `true` if `block_id` is forbidden as a landing surface.
    pub fn is_blacklisted(&self, block_id: &str) -> bool {
        let norm = strip_minecraft_prefix(block_id);
        if self.block_all_leaves && norm.ends_with("_leaves") {
            return true;
        }
        self.exact.iter().any(|b| b == &norm)
    }

    /// Returns `true` if `block_id` is a safe solid ground block to stand on.
    pub fn is_safe_ground(&self, block_id: &str) -> bool {
        if is_air_block(block_id) || is_fluid_or_hazard(block_id) {
            return false;
        }
        !self.is_blacklisted(block_id)
    }
}

/// Scans a vertical block column (queried via `block_at(y)`) for a safe standing Y coordinate
/// (the player's feet block, with safe solid ground at `y - 1` and air at `y` and `y + 1`).
pub fn find_safe_y<F>(
    world_type: RtpWorldType,
    min_y: i32,
    max_y: i32,
    blacklist: &BlacklistMatcher,
    mut block_at: F,
) -> Option<i32>
where
    F: FnMut(i32) -> Option<String>,
{
    match world_type {
        RtpWorldType::Normal => {
            // Top-down scan from max_y down to min_y: find highest non-air block, verify it's safe
            // ground and has 2 air blocks directly above it.
            let top = max_y.saturating_sub(2);
            if top < min_y {
                return None;
            }
            for ground_y in (min_y..=top).rev() {
                let ground = block_at(ground_y)?;
                if is_air_block(&ground) {
                    continue;
                }
                if !blacklist.is_safe_ground(&ground) {
                    return None;
                }
                let feet = block_at(ground_y + 1)?;
                let head = block_at(ground_y + 2)?;
                if is_air_block(&feet) && is_air_block(&head) {
                    return Some(ground_y + 1);
                }
                return None;
            }
            None
        }
        RtpWorldType::Nether => {
            // Nether ceiling cap: NEVER land on or above the y=127 bedrock roof.
            let ceiling = max_y.min(125);
            let floor = min_y.max(1);
            if ceiling <= floor + 2 {
                return None;
            }
            // Scan downward from below the roof looking for an enclosed cavity with 2 air blocks
            // standing atop a safe non-blacklisted block.
            for ground_y in (floor..=(ceiling - 2)).rev() {
                let ground = block_at(ground_y)?;
                if !blacklist.is_safe_ground(&ground) {
                    continue;
                }
                let feet = block_at(ground_y + 1)?;
                let head = block_at(ground_y + 2)?;
                if is_air_block(&feet) && is_air_block(&head) {
                    return Some(ground_y + 1);
                }
            }
            None
        }
    }
}

/// Checks if `actual_biome` satisfies `allowed_biomes` (empty list allows every biome).
pub fn biome_matches(actual_biome: &str, allowed_biomes: &[String]) -> bool {
    if allowed_biomes.is_empty() {
        return true;
    }
    let norm_actual = strip_minecraft_prefix(actual_biome);
    allowed_biomes
        .iter()
        .any(|allowed| strip_minecraft_prefix(allowed) == norm_actual)
}

/// Normalizes a BetterRTP/Bukkit sound identifier (e.g. `entity_tnt_primed`) into a Minecraft
/// 1.21 sound event ID (`minecraft:entity.tnt.primed`).
pub fn normalize_sound_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "minecraft:entity.enderman.teleport".to_owned();
    }
    if trimmed.contains(':') && trimmed.contains('.') {
        return trimmed.to_ascii_lowercase();
    }
    let clean = strip_minecraft_prefix(trimmed);
    match clean.as_str() {
        "entity_tnt_primed" => "minecraft:entity.tnt.primed".to_owned(),
        "entity_generic_explode" => "minecraft:entity.generic.explode".to_owned(),
        "entity_enderman_teleport" => "minecraft:entity.enderman.teleport".to_owned(),
        "entity_experience_orb_pickup" => "minecraft:entity.experience_orb.pickup".to_owned(),
        "block_note_block_pling" => "minecraft:block.note_block.pling".to_owned(),
        other => {
            if other.contains('.') {
                format!("minecraft:{other}")
            } else {
                format!("minecraft:{}", other.replace('_', "."))
            }
        }
    }
}

/// Normalizes a BetterRTP/ParticleLib particle name (e.g. `EXPLOSION_NORMAL`, `CRIT`) into a
/// Minecraft 1.21 particle identifier (`minecraft:poof`, `minecraft:crit`).
pub fn normalize_particle_id(raw: &str) -> String {
    let clean = strip_minecraft_prefix(raw);
    match clean.as_str() {
        "explosion_normal" | "explode" => "minecraft:poof".to_owned(),
        "explosion_large" => "minecraft:explosion".to_owned(),
        "explosion_huge" => "minecraft:explosion_emitter".to_owned(),
        "crit" => "minecraft:crit".to_owned(),
        "crit_magic" => "minecraft:enchanted_hit".to_owned(),
        "portal" => "minecraft:portal".to_owned(),
        "villager_happy" => "minecraft:happy_villager".to_owned(),
        "spell_witch" => "minecraft:witch".to_owned(),
        "smoke_normal" => "minecraft:smoke".to_owned(),
        "smoke_large" => "minecraft:large_smoke".to_owned(),
        "flame" => "minecraft:flame".to_owned(),
        "heart" => "minecraft:heart".to_owned(),
        "cloud" => "minecraft:cloud".to_owned(),
        "end_rod" => "minecraft:end_rod".to_owned(),
        "totem" => "minecraft:totem_of_undying".to_owned(),
        other => format!("minecraft:{other}"),
    }
}
