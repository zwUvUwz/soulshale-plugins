//! Permission group perk resolver (`vip`, `mvp`, `pro`, and custom tiers from `config.yml`).

use crate::config::RadarConfig;

/// Default particle list available to every player.
pub const DEFAULT_PARTICLES: &[&str] = &["END_ROD"];

/// Default colors available to every player.
pub const DEFAULT_COLORS: &[&str] = &["WHITE", "GREEN"];

/// All supported trail colors matching `ColorSelectGUI`.
pub const ALL_COLORS: &[&str] = &[
    "WHITE", "GREEN", "AQUA", "RED", "GOLD", "PURPLE", "PINK", "RAINBOW",
];

/// Effective permission perks resolved for a player.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedPermissions {
    /// Highest matching group name (e.g. `"pro"`, `"mvp"`, `"vip"`), or `None`.
    pub group_name: Option<String>,
    /// Effective maximum energy capacity in seconds.
    pub max_energy_seconds: f64,
    /// Effective recharge rate in seconds per real second.
    pub recharge_rate_per_second: f64,
    /// Effective ore scan radius in blocks.
    pub scan_radius: i32,
    /// Whether player tracking omits notifying the target.
    pub silent_track: bool,
    /// Whether radar ignores battery drain.
    pub bypass_energy: bool,
    /// Whether player tracking bypasses target privacy settings.
    pub bypass_privacy: bool,
    /// Whether custom waypoint icon input is unlocked.
    pub allow_custom_icon: bool,
    /// Unlocked trail particles.
    pub unlocked_particles: Vec<String>,
    /// Unlocked trail colors.
    pub unlocked_colors: Vec<String>,
}

/// Resolves effective perks from a predicate checking whether the player holds a permission node.
#[must_use]
pub fn resolve_permissions(
    cfg: &RadarConfig,
    is_admin: bool,
    has_perm: impl Fn(&str) -> bool,
) -> ResolvedPermissions {
    let mut best_group: Option<String> = None;
    let mut max_mult = 1.0_f64;
    let mut recharge_mult = 1.0_f64;
    let mut radius_bonus = 0_i32;
    let mut silent_track = is_admin;
    let mut bypass_energy = is_admin || has_perm("radarnav.bypass.energy");
    let mut bypass_privacy = is_admin || has_perm("radarnav.bypass.privacy");
    let mut allow_custom_icon = is_admin;
    let mut particles: Vec<String> = DEFAULT_PARTICLES.iter().map(|s| (*s).to_owned()).collect();
    let mut colors: Vec<String> = DEFAULT_COLORS.iter().map(|s| (*s).to_owned()).collect();

    if cfg.permissions.enabled {
        for (name, group) in &cfg.permissions.groups {
            if group.permission.is_empty() || !has_perm(&group.permission) {
                continue;
            }
            if group.max_energy_multiplier >= max_mult {
                best_group = Some(name.clone());
                max_mult = group.max_energy_multiplier;
            }
            recharge_mult = recharge_mult.max(group.recharge_rate_multiplier);
            radius_bonus = radius_bonus.max(group.scan_radius_bonus);
            silent_track |= group.silent_track;
            bypass_energy |= group.bypass_energy;
            bypass_privacy |= group.bypass_privacy;
            allow_custom_icon |= group.allow_custom_icon;
            for p in &group.unlocked_particles {
                let upper = p.to_ascii_uppercase();
                if !particles.contains(&upper) {
                    particles.push(upper);
                }
            }
            if group.unlocked_colors.is_empty() {
                for c in ALL_COLORS {
                    let owned = (*c).to_owned();
                    if !colors.contains(&owned) {
                        colors.push(owned);
                    }
                }
            } else {
                for c in &group.unlocked_colors {
                    let upper = c.to_ascii_uppercase();
                    if !colors.contains(&upper) {
                        colors.push(upper);
                    }
                }
            }
        }
    }

    if is_admin {
        for c in ALL_COLORS {
            let owned = (*c).to_owned();
            if !colors.contains(&owned) {
                colors.push(owned);
            }
        }
    } else {
        for c in ALL_COLORS {
            let node = format!("radarnav.color.{}", c.to_ascii_lowercase());
            if has_perm(&node) {
                let owned = (*c).to_owned();
                if !colors.contains(&owned) {
                    colors.push(owned);
                }
            }
        }
    }

    ResolvedPermissions {
        group_name: best_group,
        max_energy_seconds: cfg.energy.max_seconds * max_mult.max(0.1),
        recharge_rate_per_second: cfg.energy.recharge.rate_per_second * recharge_mult.max(0.1),
        scan_radius: (cfg.scanner.radius + radius_bonus).max(4),
        silent_track,
        bypass_energy,
        bypass_privacy,
        allow_custom_icon,
        unlocked_particles: particles,
        unlocked_colors: colors,
    }
}

/// Checks if a color key is unlocked for a resolved permission set.
#[must_use]
pub fn is_color_unlocked(perms: &ResolvedPermissions, color: &str) -> bool {
    let upper = color.to_ascii_uppercase();
    perms.unlocked_colors.iter().any(|c| c == &upper)
}
