//! Visibility, group permission selection, distance refresh culling, sneak opacity,
//! through-wall opacity, and look-cone math.
//!
//! All functions in this module are pure and deterministic so they can be unit-tested
//! without a running Soulshale host.

use soulshale_abi::Vec3;

use super::config::{
    DistanceRefreshCullingConfig, NameTagProfile, NameTagSettings, TextAlignment, ThroughWallMode,
    VisibilityConfig,
};

/// Selects the highest-priority / first-declared [`NameTagProfile`] that matches the player's
/// permissions.
///
/// Evaluation rules matching `UnlimitedNameTags`:
/// 1. Iterate `settings.name_tags` in configured order (already sorted by explicit priority when
///    present, preserving YAML declaration order otherwise).
/// 2. Pick the first profile whose `permission` is `None`/empty OR `has_perm(perm)` returns `true`.
/// 3. If none match, fall back to the profile with `id == "default"` (case-insensitive), or the
///    last profile if no `"default"` exists.
#[must_use]
pub fn select_nametag_profile(
    settings: &NameTagSettings,
    mut has_perm: impl FnMut(&str) -> bool,
) -> Option<&NameTagProfile> {
    if settings.name_tags.is_empty() {
        return None;
    }
    for profile in &settings.name_tags {
        match profile.permission.as_deref() {
            None | Some("") => return Some(profile),
            Some(perm) if has_perm(perm) => return Some(profile),
            _ => {}
        }
    }
    settings
        .name_tags
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case("default"))
        .or_else(|| settings.name_tags.last())
}

/// Computes the refresh interval in ticks for an owner given the distance to their nearest viewer.
///
/// Matches UnlimitedNameTags v7 `distanceRefreshCulling`:
/// - Disabled -> `base_interval`
/// - No viewer (`None`) -> `max(base_interval, max_interval)`
/// - `distance <= near_distance` -> `base_interval`
/// - `distance >= max_distance` -> `max(base_interval, max_interval)`
/// - Between `near_distance` and `max_distance`:
///   `t = (distance - near_distance) / (max_distance - near_distance)`
///   `interval = round(base + (max - base) * t^curve)`
#[must_use]
pub fn compute_refresh_interval(
    nearest_viewer_distance: Option<f64>,
    base_interval: u64,
    culling: &DistanceRefreshCullingConfig,
) -> u64 {
    let base = base_interval.max(1);
    if !culling.enabled {
        return base;
    }
    let max_i = culling.max_interval.max(base);
    let Some(dist) = nearest_viewer_distance else {
        return max_i;
    };
    if !dist.is_finite() || dist <= culling.near_distance {
        return base;
    }
    if dist >= culling.max_distance || culling.max_distance <= culling.near_distance {
        return max_i;
    }

    let span = culling.max_distance - culling.near_distance;
    let t = ((dist - culling.near_distance) / span).clamp(0.0, 1.0);
    let factor = t.powf(culling.curve.max(0.01));
    let delta = (max_i - base) as f64;
    let computed = base as f64 + delta * factor;
    (computed.round() as u64).clamp(base, max_i)
}

/// Converts a Minecraft signed `text_opacity` byte (`-1` = 255 fully opaque) into an unsigned
/// alpha value `0..=255`.
#[inline]
#[must_use]
pub const fn opacity_i8_to_u8(opacity: i8) -> u8 {
    opacity.cast_unsigned()
}

/// Computes the effective unsigned `text_opacity` byte sent in `TextDisplay` metadata index 26.
///
/// - Normal: `base_opacity` (unsigned; `-1` -> `255`)
/// - Sneaking: `min(base, sneak_opacity)`
/// - Obscured behind a wall (`ThroughWallMode::Obscured`): `min(base, obscured_opacity)`
/// - Both sneaking and obscured: the dimmer (minimum unsigned alpha) of both.
#[must_use]
pub fn compute_effective_opacity(
    base_opacity: i8,
    sneaking: bool,
    sneak_opacity: i8,
    obscured_behind_wall: bool,
    obscured_opacity: i8,
) -> u8 {
    let mut alpha = opacity_i8_to_u8(base_opacity);
    if sneaking {
        alpha = alpha.min(opacity_i8_to_u8(sneak_opacity));
    }
    if obscured_behind_wall {
        alpha = alpha.min(opacity_i8_to_u8(obscured_opacity));
    }
    alpha
}

/// Computes the `TextDisplay` metadata index 27 flags byte:
/// - `0x01`: shadow
/// - `0x02`: see_through (suppressed when sneaking or when `ThroughWallMode::Hide`)
/// - `0x04`: default_background
/// - `0x08`: align left
/// - `0x10`: align right
#[must_use]
pub const fn compute_text_display_flags(
    shadowed: bool,
    see_through: bool,
    default_background: bool,
    alignment: TextAlignment,
    sneaking: bool,
    through_wall_mode: ThroughWallMode,
) -> u8 {
    let mut flags = 0u8;
    if shadowed {
        flags |= 0x01;
    }
    let effective_see_through = match through_wall_mode {
        ThroughWallMode::Hide => false,
        ThroughWallMode::SeeThrough | ThroughWallMode::Obscured => see_through && !sneaking,
    };
    if effective_see_through {
        flags |= 0x02;
    }
    if default_background {
        flags |= 0x04;
    }
    match alignment {
        TextAlignment::Center => {}
        TextAlignment::Left => flags |= 0x08,
        TextAlignment::Right => flags |= 0x10,
    }
    flags
}

/// Euclidean distance between two 3D points.
#[inline]
#[must_use]
pub fn distance_3d(a: Vec3, b: Vec3) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    let dz = a.z - b.z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Returns `true` if a viewer at `viewer_eye` looking in `(yaw_deg, pitch_deg)` is pointing
/// within an interaction cone of the target player's torso (`target_feet + (0, 1.0, 0)`).
#[must_use]
pub fn is_viewer_looking_at(
    viewer_eye: Vec3,
    yaw_deg: f32,
    pitch_deg: f32,
    target_feet: Vec3,
    max_distance: f64,
) -> bool {
    let target_center = Vec3 {
        x: target_feet.x,
        y: target_feet.y + 1.0,
        z: target_feet.z,
    };
    let to_x = target_center.x - viewer_eye.x;
    let to_y = target_center.y - viewer_eye.y;
    let to_z = target_center.z - viewer_eye.z;
    let dist = (to_x * to_x + to_y * to_y + to_z * to_z).sqrt();
    if dist < 1e-4 {
        return true;
    }
    if dist > max_distance {
        return false;
    }

    let yaw = f64::from(yaw_deg).to_radians();
    let pitch = f64::from(pitch_deg).to_radians();
    let cos_pitch = pitch.cos();
    let look_x = -yaw.sin() * cos_pitch;
    let look_y = -pitch.sin();
    let look_z = yaw.cos() * cos_pitch;

    // Project target onto look ray and check perpendicular distance against a generous hitbox radius
    let along = to_x * look_x + to_y * look_y + to_z * look_z;
    if along <= 0.0 {
        return false;
    }
    let perp_sq = (dist * dist - along * along).max(0.0);
    // Allow 0.85 blocks base radius + ~6° angular cone at distance
    let allowed = 0.85 + 0.11 * along;
    perp_sq <= allowed * allowed
}

/// Evaluates whether an owner may see their own nametag given global config, permission, and
/// optional per-player toggle override (`/unt toggleown`).
#[must_use]
pub fn can_see_own_nametag(
    visibility: &VisibilityConfig,
    has_own_perm: bool,
    per_player_override: Option<bool>,
) -> bool {
    if !has_own_perm {
        return false;
    }
    if visibility.show_own_nametag {
        per_player_override.unwrap_or(true)
    } else if visibility.allow_per_player_show_own_when_global_disabled {
        per_player_override.unwrap_or(false)
    } else {
        false
    }
}

/// Inputs to determine whether a viewer should see an owner's nametag and with what occlusion.
#[derive(Clone, Copy, Debug)]
pub struct ViewerVisibilityInput {
    pub is_self: bool,
    pub owner_hidden_by_api: bool,
    pub owner_hidden_by_cmd: bool,
    pub owner_hidden_by_default: bool,
    pub owner_in_disabled_world: bool,
    pub owner_spectator: bool,
    pub owner_dead: bool,
    pub owner_invisible: bool,
    pub viewer_has_show_perm: bool,
    pub viewer_has_own_perm: bool,
    pub owner_show_own_override: Option<bool>,
    pub within_view_distance: bool,
    pub looking_at_owner: bool,
    pub line_of_sight_blocked: bool,
    pub owner_disguised: bool,
    pub viewer_has_disguise_seethrough: bool,
}

/// Result of per-viewer visibility evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerVisibility {
    /// Do not spawn / despawn nametag displays for this viewer.
    Hidden,
    /// Show normally (full opacity or sneak opacity).
    Visible,
    /// Show dimmed behind blocks (`ThroughWallMode::Obscured`).
    Obscured,
}

/// Evaluates whether an owner's nametag is hidden, visible, or obscured for a given viewer.
#[must_use]
pub fn evaluate_viewer_visibility(
    cfg: &VisibilityConfig,
    input: ViewerVisibilityInput,
) -> ViewerVisibility {
    if input.owner_hidden_by_api
        || input.owner_hidden_by_cmd
        || input.owner_in_disabled_world
        || input.owner_spectator
        || input.owner_dead
        || input.owner_invisible
    {
        return ViewerVisibility::Hidden;
    }

    if cfg.hide_when_disguised
        && input.owner_disguised
        && !(cfg.allow_disguised_seethrough && input.viewer_has_disguise_seethrough)
    {
        return ViewerVisibility::Hidden;
    }

    if input.is_self {
        if can_see_own_nametag(cfg, input.viewer_has_own_perm, input.owner_show_own_override) {
            return ViewerVisibility::Visible;
        }
        return ViewerVisibility::Hidden;
    }

    if input.owner_hidden_by_default || !input.viewer_has_show_perm || !input.within_view_distance {
        return ViewerVisibility::Hidden;
    }

    if cfg.show_while_looking && !input.looking_at_owner {
        return ViewerVisibility::Hidden;
    }

    if input.line_of_sight_blocked {
        return match cfg.through_wall_mode {
            ThroughWallMode::SeeThrough => ViewerVisibility::Visible,
            ThroughWallMode::Obscured => ViewerVisibility::Obscured,
            ThroughWallMode::Hide => ViewerVisibility::Hidden,
        };
    }

    ViewerVisibility::Visible
}
