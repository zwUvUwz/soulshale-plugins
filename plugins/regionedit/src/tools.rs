//! Brush bindings, super-pickaxe modes, and WorldEdit CUI handshake helper.

use crate::error::{RegionEditError, RegionResult};

/// Brush kind bound to a held item type (`//br`).
#[derive(Clone, Debug, PartialEq)]
pub enum BrushKind {
    /// Sphere brush (`//br sphere <pattern> [radius]`).
    Sphere {
        /// WorldEdit pattern string.
        pattern: String,
        /// Radius in blocks.
        radius: i32,
        /// Hollow shell flag (`-h`).
        hollow: bool,
    },
    /// Cylinder brush (`//br cyl <pattern> [radius] [height]`).
    Cylinder {
        /// WorldEdit pattern string.
        pattern: String,
        /// Horizontal radius in blocks.
        radius: i32,
        /// Cylinder height in blocks.
        height: i32,
        /// Hollow shell flag (`-h`).
        hollow: bool,
    },
    /// Smooth brush (`//br smooth [radius] [iterations]`).
    Smooth {
        /// Smoothing radius in blocks.
        radius: i32,
        /// Number of smoothing passes.
        iterations: usize,
    },
    /// Clipboard brush (`//br clipboard [-a]`).
    Clipboard {
        /// Skip air blocks when stamping.
        skip_air: bool,
    },
}

/// Active brush binding attached to a specific item type (e.g. `minecraft:wooden_shovel`).
#[derive(Clone, Debug)]
pub struct BrushBinding {
    /// Active brush tool definition.
    pub kind: BrushKind,
    /// Optional target mask (`//mask`) restricting which blocks the brush may modify.
    pub mask: Option<String>,
}

impl BrushBinding {
    /// Returns the brush radius for limit checks and `//size`.
    pub const fn radius(&self) -> i32 {
        match &self.kind {
            BrushKind::Sphere { radius, .. }
            | BrushKind::Cylinder { radius, .. }
            | BrushKind::Smooth { radius, .. } => *radius,
            BrushKind::Clipboard { .. } => 0,
        }
    }

    /// Updates the brush radius (returns `false` for brushes without a radius).
    pub fn set_radius(&mut self, next: i32) -> bool {
        match &mut self.kind {
            BrushKind::Sphere { radius, .. }
            | BrushKind::Cylinder { radius, .. }
            | BrushKind::Smooth { radius, .. } => {
                *radius = next;
                true
            }
            BrushKind::Clipboard { .. } => false,
        }
    }

    /// Updates the brush pattern (returns `false` for smooth/clipboard brushes).
    pub fn set_pattern(&mut self, pat: String) -> bool {
        match &mut self.kind {
            BrushKind::Sphere { pattern, .. } | BrushKind::Cylinder { pattern, .. } => {
                *pattern = pat;
                true
            }
            BrushKind::Smooth { .. } | BrushKind::Clipboard { .. } => false,
        }
    }
}

/// Super-pickaxe mode (`//sp` / `//superpickaxe`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SuperPickaxeMode {
    /// Disabled.
    #[default]
    Off,
    /// Instant single-block break.
    Single,
    /// Breaks a cube/area of radius `r` around the mined block.
    Area(i32),
    /// Flood-fill breaks connected matching blocks within radius `r`.
    Recursive(i32),
}

/// Parses `//br` arguments into a [`BrushKind`] (`None` when unbinding via `none`/`unbind`).
pub fn parse_brush_args(args: &str, max_radius: i32) -> RegionResult<Option<BrushKind>> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some(&sub) = tokens.first() else {
        return Err(RegionEditError::InvalidInput(
            "Usage: //br <sphere|cyl|smooth|clipboard|none> ...".to_owned(),
        ));
    };
    let cap = if max_radius > 0 { max_radius } else { 32 };
    match sub.to_ascii_lowercase().as_str() {
        "none" | "unbind" | "off" | "clear" => Ok(None),
        "sphere" | "s" => {
            let mut hollow = false;
            let mut pos_args = Vec::new();
            for &t in &tokens[1..] {
                if t == "-h" {
                    hollow = true;
                } else {
                    pos_args.push(t);
                }
            }
            let Some(&pat) = pos_args.first() else {
                return Err(RegionEditError::InvalidInput(
                    "Usage: //br sphere [-h] <pattern> [radius]".to_owned(),
                ));
            };
            let radius = pos_args
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(3)
                .clamp(1, cap);
            Ok(Some(BrushKind::Sphere {
                pattern: pat.to_owned(),
                radius,
                hollow,
            }))
        }
        "cyl" | "cylinder" | "c" => {
            let mut hollow = false;
            let mut pos_args = Vec::new();
            for &t in &tokens[1..] {
                if t == "-h" {
                    hollow = true;
                } else {
                    pos_args.push(t);
                }
            }
            let Some(&pat) = pos_args.first() else {
                return Err(RegionEditError::InvalidInput(
                    "Usage: //br cyl [-h] <pattern> [radius] [height]".to_owned(),
                ));
            };
            let radius = pos_args
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(3)
                .clamp(1, cap);
            let height = pos_args
                .get(2)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1)
                .clamp(1, 64);
            Ok(Some(BrushKind::Cylinder {
                pattern: pat.to_owned(),
                radius,
                height,
                hollow,
            }))
        }
        "smooth" => {
            let radius = tokens
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(3)
                .clamp(1, cap);
            let iterations = tokens
                .get(2)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 5);
            Ok(Some(BrushKind::Smooth { radius, iterations }))
        }
        "clipboard" | "copy" => {
            let skip_air = tokens[1..].iter().any(|&t| t == "-a");
            Ok(Some(BrushKind::Clipboard { skip_air }))
        }
        other => Err(RegionEditError::InvalidInput(format!(
            "Unknown brush '{other}' (expected sphere|cyl|smooth|clipboard|none)."
        ))),
    }
}

/// Parses `//sp` / `//superpickaxe` arguments.
pub fn parse_super_pickaxe_args(args: &str, max_size: i32) -> RegionResult<SuperPickaxeMode> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let Some(&sub) = tokens.first() else {
        return Err(RegionEditError::InvalidInput(
            "Usage: //sp <single|area <r>|recursive <r>|off>".to_owned(),
        ));
    };
    let cap = if max_size > 0 { max_size } else { 5 };
    match sub.to_ascii_lowercase().as_str() {
        "off" | "none" | "disable" => Ok(SuperPickaxeMode::Off),
        "single" | "on" => Ok(SuperPickaxeMode::Single),
        "area" => {
            let r = tokens
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(1)
                .clamp(1, cap);
            Ok(SuperPickaxeMode::Area(r))
        }
        "recursive" | "recur" => {
            let r = tokens
                .get(1)
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(2)
                .clamp(1, cap);
            Ok(SuperPickaxeMode::Recursive(r))
        }
        other => Err(RegionEditError::InvalidInput(format!(
            "Unknown super-pickaxe mode '{other}' (expected single|area|recursive|off)."
        ))),
    }
}

/// Formats a WorldEdit CUI (`worldedit:cui`) packet payload for cuboid selection bounds.
pub fn format_cui_cuboid(
    pos1: Option<crate::geometry::Vec3i>,
    pos2: Option<crate::geometry::Vec3i>,
) -> Vec<String> {
    let mut frames = vec!["s|cuboid".to_owned()];
    if let Some(p) = pos1 {
        frames.push(format!("p|0|{}|{}|{}|0", p.x, p.y, p.z));
    }
    if let Some(p) = pos2 {
        frames.push(format!("p|1|{}|{}|{}|0", p.x, p.y, p.z));
    }
    frames
}

/// Sends a WorldEdit CUI (`worldedit:cui`) update via Soulshale's `Player::plugin_message`.
pub fn send_cui_cuboid(
    player: soulshale_plugin::abi::Uuid,
    enabled: bool,
    pos1: Option<crate::geometry::Vec3i>,
    pos2: Option<crate::geometry::Vec3i>,
) {
    if !enabled {
        return;
    }
    let p = soulshale_plugin::Player::new(player);
    for frame in format_cui_cuboid(pos1, pos2) {
        let _ = p.plugin_message("worldedit:cui", frame.as_bytes());
    }
}
