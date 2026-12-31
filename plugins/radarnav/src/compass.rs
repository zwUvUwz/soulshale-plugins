//! Pure 360° compass bearing math, HUD formatting, radar item detection, and ore clustering.
//!
//! Mirrors the exact math from Java `ActionBarManager`, `BossBarManager`, `ScannerManager`,
//! and `RadarManager.isHoldingRadar`.

use crate::config::{
    DirectionIcons, DistanceColorConfig, LangConfig, strip_legacy_codes, substitute,
};

/// 16-slot compass ring matching `ActionBarManager.getCompassBar`.
const COMPASS_RING: [&str; 16] = [
    "N", "·", "NE", "·", "E", "·", "SE", "·", "S", "·", "SW", "·", "W", "·", "NW", "·",
];

/// 8 cardinal/intercardinal relative direction sectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectionSector {
    /// `[-22.5, 22.5]`
    Front,
    /// `(22.5, 67.5)`
    FrontRight,
    /// `[67.5, 112.5]`
    Right,
    /// `(112.5, 157.5)`
    BackRight,
    /// `>= 157.5 || <= -157.5`
    Back,
    /// `(-157.5, -112.5)`
    BackLeft,
    /// `[-112.5, -67.5]`
    Left,
    /// `(-67.5, -22.5)`
    FrontLeft,
}

/// Normalizes an angle in degrees into `[-180.0, 180.0]`.
#[must_use]
pub fn normalize_180(mut deg: f64) -> f64 {
    deg %= 360.0;
    if deg > 180.0 {
        deg -= 360.0;
    } else if deg < -180.0 {
        deg += 360.0;
    }
    deg
}

/// Computes signed relative yaw in `[-180.0, 180.0]` from viewer `(ex, ez, eye_yaw)` to `(tx, tz)`.
///
/// Uses Minecraft yaw convention where `0° = +Z (South)`, `90° = -X (West)`, `180° = -Z (North)`,
/// `-90° = +X (East)`.
#[must_use]
pub fn relative_yaw(ex: f64, ez: f64, eye_yaw: f64, tx: f64, tz: f64) -> f64 {
    let dx = tx - ex;
    let dz = tz - ez;
    let target_yaw = (-dx).atan2(dz).to_degrees();
    normalize_180(target_yaw - eye_yaw)
}

/// Maps a relative yaw in degrees to one of the 8 [`DirectionSector`] buckets.
#[must_use]
pub fn direction_sector(rel_deg: f64) -> DirectionSector {
    let rel = normalize_180(rel_deg);
    if (-22.5..=22.5).contains(&rel) {
        DirectionSector::Front
    } else if rel > 22.5 && rel < 67.5 {
        DirectionSector::FrontRight
    } else if (67.5..=112.5).contains(&rel) {
        DirectionSector::Right
    } else if rel > 112.5 && rel < 157.5 {
        DirectionSector::BackRight
    } else if !(-157.5..=157.5).contains(&rel) || (rel.abs() - 157.5).abs() < f64::EPSILON {
        DirectionSector::Back
    } else if rel > -157.5 && rel < -112.5 {
        DirectionSector::BackLeft
    } else if (-112.5..=-67.5).contains(&rel) {
        DirectionSector::Left
    } else {
        DirectionSector::FrontLeft
    }
}

/// Resolves the localized direction icon from `config.yml`'s `direction:` table.
#[must_use]
pub fn direction_icon(rel_deg: f64, icons: &DirectionIcons) -> &str {
    match direction_sector(rel_deg) {
        DirectionSector::Front => &icons.front,
        DirectionSector::FrontRight => &icons.front_right,
        DirectionSector::Right => &icons.right,
        DirectionSector::BackRight => &icons.back_right,
        DirectionSector::Back => &icons.back,
        DirectionSector::BackLeft => &icons.back_left,
        DirectionSector::Left => &icons.left,
        DirectionSector::FrontLeft => &icons.front_left,
    }
}

/// Renders the 7-slot sliding 360° compass bar centered on `yaw` matching `ActionBarManager`.
#[must_use]
pub fn compass_bar_360(yaw: f64) -> String {
    let yaw_norm = ((yaw % 360.0) + 360.0) % 360.0;
    let center = ((yaw_norm / 22.5).round() as isize).rem_euclid(16);
    let mut out = String::from("&8[");
    for offset in -3..=3 {
        let idx = (center + offset).rem_euclid(16) as usize;
        let label = COMPASS_RING[idx];
        if offset == 0 {
            out.push_str("&e&l");
            out.push_str(label);
            out.push_str("&8");
        } else {
            out.push_str("&7");
            out.push_str(label);
            out.push_str("&8");
        }
        if offset < 3 {
            out.push(' ');
        }
    }
    out.push_str("&8]");
    out
}

/// Selects the legacy distance color code (`&a&l`, `&e&l`, or `&c&l`).
#[must_use]
pub fn distance_color(dist: f64, cfg: &DistanceColorConfig) -> &'static str {
    if dist <= cfg.near_max {
        "&a&l"
    } else if dist <= cfg.mid_max {
        "&e&l"
    } else {
        "&c&l"
    }
}

/// Formats remaining energy seconds as `(minutes, seconds)` zero-padded strings.
#[must_use]
pub fn format_energy_mm_ss(energy_seconds: f64) -> (String, String) {
    let total = energy_seconds.max(0.0).floor() as u64;
    let mins = total / 60;
    let secs = total % 60;
    (format!("{mins:02}"), format!("{secs:02}"))
}

/// Computes rounded integer battery percentage clamped to `[0, 100]`.
#[must_use]
pub fn energy_percent(energy_seconds: f64, max_seconds: f64) -> u32 {
    if max_seconds <= 0.0 {
        return 0;
    }
    ((energy_seconds / max_seconds).clamp(0.0, 1.0) * 100.0).round() as u32
}

/// Returns BossBar color key matching `BossBarManager` thresholds (`<0.2 RED`, `<0.5 YELLOW`, else `GREEN`).
#[must_use]
pub fn bossbar_color_tier(energy_seconds: f64, max_seconds: f64) -> &'static str {
    let ratio = if max_seconds > 0.0 {
        (energy_seconds / max_seconds).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if ratio < 0.2 {
        "RED"
    } else if ratio < 0.5 {
        "YELLOW"
    } else {
        "GREEN"
    }
}

/// Scales horizontal coordinates between Overworld and Nether (`8:1`).
#[must_use]
pub fn nether_scaled_pos(from_world: &str, to_world: &str, x: f64, z: f64) -> Option<(f64, f64)> {
    let from_nether = from_world.ends_with("_nether");
    let to_nether = to_world.ends_with("_nether");
    let from_overworld = !from_nether && !from_world.ends_with("_the_end");
    let to_overworld = !to_nether && !to_world.ends_with("_the_end");

    if from_overworld && to_nether {
        Some((x * 8.0, z * 8.0))
    } else if from_nether && to_overworld {
        Some((x / 8.0, z / 8.0))
    } else {
        None
    }
}

/// Renders a HUD line using `config.yml`'s template placeholders.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn render_hud_line(
    template: &str,
    energy_seconds: f64,
    max_energy_seconds: f64,
    ore_name: &str,
    distance: f64,
    delta_y: f64,
    rel_deg: f64,
    radius: i32,
    dist_cfg: &DistanceColorConfig,
    icons: &DirectionIcons,
    lang: &LangConfig,
) -> String {
    let (em, es) = format_energy_mm_ss(energy_seconds);
    let pct = energy_percent(energy_seconds, max_energy_seconds).to_string();
    let dist_str = format!("{distance:.1}");
    let dist_color = distance_color(distance, dist_cfg);
    let y_diff = lang.y_diff(delta_y);
    let dir = direction_icon(rel_deg, icons);
    let radius_str = radius.to_string();
    substitute(
        template,
        &[
            ("energy_m", &em),
            ("energy_s", &es),
            ("energy_pct", &pct),
            ("ore_name", ore_name),
            ("distance", &dist_str),
            ("dist_color", dist_color),
            ("y_diff", &y_diff),
            ("direction", dir),
            ("radius", &radius_str),
        ],
    )
}

/// Returns `true` if the held item qualifies as a radar item per `item-detection` rules.
#[must_use]
pub fn is_radar_item(
    require_item: bool,
    item_key: Option<&str>,
    display_name: Option<&str>,
    keywords: &[String],
) -> bool {
    if !require_item {
        return true;
    }
    let Some(key) = item_key else {
        return false;
    };
    let clean_key = key.strip_prefix("minecraft:").unwrap_or(key).to_ascii_lowercase();
    if matches!(clean_key.as_str(), "compass" | "recovery_compass") {
        return true;
    }
    if let Some(name) = display_name {
        let upper = strip_legacy_codes(name).to_uppercase();
        if keywords
            .iter()
            .any(|kw| !kw.is_empty() && upper.contains(&kw.to_uppercase()))
        {
            return true;
        }
    }
    false
}

/// Raw ore block position paired with its normalized block ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OreHit {
    /// Block ID without namespace.
    pub id: String,
    /// Block X.
    pub x: i32,
    /// Block Y.
    pub y: i32,
    /// Block Z.
    pub z: i32,
}

/// Clustered ore vein result matching Java `VeinResult`.
#[derive(Clone, Debug, PartialEq)]
pub struct VeinCluster {
    /// Block ID without namespace.
    pub ore_id: String,
    /// Center X of the cluster.
    pub x: f64,
    /// Topmost Y of the cluster (used for hologram anchor & elevation delta).
    pub y: f64,
    /// Center Z of the cluster.
    pub z: f64,
    /// Number of ore blocks merged into this vein.
    pub count: usize,
    /// Distance from scanner origin.
    pub distance: f64,
}

/// Union-find root lookup with path compression.
fn find_root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Groups nearby matching ore hits into vein clusters sorted closest-first, capped at `max_veins`.
#[must_use]
pub fn cluster_ores(
    hits: &[OreHit],
    origin_x: f64,
    origin_y: f64,
    origin_z: f64,
    merge_radius: f64,
    max_veins: usize,
) -> Vec<VeinCluster> {
    if hits.is_empty() || max_veins == 0 {
        return Vec::new();
    }
    // Bound pairwise clustering work to prevent O(N^2) tick stalls on giant ore veins.
    let hits = if hits.len() > 512 { &hits[..512] } else { hits };
    let n = hits.len();
    let merge_sq = merge_radius * merge_radius;
    let mut parent: Vec<usize> = (0..n).collect();

    for i in 0..n {
        for j in (i + 1)..n {
            if hits[i].id != hits[j].id {
                continue;
            }
            let dx = f64::from(hits[i].x - hits[j].x);
            let dy = f64::from(hits[i].y - hits[j].y);
            let dz = f64::from(hits[i].z - hits[j].z);
            if dx * dx + dy * dy + dz * dz <= merge_sq {
                let ri = find_root(&mut parent, i);
                let rj = find_root(&mut parent, j);
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }

    let mut groups: std::collections::BTreeMap<usize, Vec<&OreHit>> =
        std::collections::BTreeMap::new();
    for (idx, hit) in hits.iter().enumerate() {
        let root = find_root(&mut parent, idx);
        groups.entry(root).or_default().push(hit);
    }

    let mut clusters: Vec<VeinCluster> = groups
        .into_values()
        .filter_map(|members| {
            let first = members.first()?;
            let count = members.len();
            let sum_x: f64 = members.iter().map(|h| f64::from(h.x) + 0.5).sum();
            let sum_z: f64 = members.iter().map(|h| f64::from(h.z) + 0.5).sum();
            let max_y: i32 = members.iter().map(|h| h.y).max().unwrap_or(first.y);
            let cx = sum_x / count as f64;
            let cy = f64::from(max_y) + 0.5;
            let cz = sum_z / count as f64;
            let dx = cx - origin_x;
            let dy = cy - origin_y;
            let dz = cz - origin_z;
            Some(VeinCluster {
                ore_id: first.id.clone(),
                x: cx,
                y: cy,
                z: cz,
                count,
                distance: (dx * dx + dy * dy + dz * dz).sqrt(),
            })
        })
        .collect();

    clusters.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    clusters.truncate(max_veins);
    clusters
}
