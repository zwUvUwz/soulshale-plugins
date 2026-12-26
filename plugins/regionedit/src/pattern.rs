//! WorldEdit-compatible Pattern & Mask parsers and evaluators.
//!
//! Supported Patterns:
//! - Single block: `stone`, `minecraft:oak_log[axis=x]`
//! - Weighted mix: `50%stone,30%cobblestone,20%andesite` or `stone,cobblestone`
//! - Clipboard pattern: `#clipboard`
//!
//! Supported Masks:
//! - Single block / state: `stone`, `air`, `oak_log[axis=y]`
//! - Comma-separated OR list: `stone,dirt,grass_block`
//! - Negation prefix: `!air`, `!water,lava`
//! - Built-in `#` masks: `#air`, `#solid`, `#existing`, `#liquid`

use rand::Rng;

use crate::clipboard::Clipboard;
use crate::config::{base_block_id, normalize_id};
use crate::error::{RegionEditError, RegionResult};
use crate::geometry::Vec3i;

/// A single weighted pattern atom.
#[derive(Clone, Debug, PartialEq)]
pub enum PatternEntry {
    /// Fixed Minecraft block state text (e.g. `minecraft:stone` or `minecraft:oak_log[axis=x]`).
    Block(String),
    /// Samples block states from the player's clipboard tiled relative to the origin.
    Clipboard,
}

/// Parsed WorldEdit pattern supporting weighted random choices and `#clipboard`.
#[derive(Clone, Debug)]
pub struct Pattern {
    entries: Vec<(f64, PatternEntry)>,
    total_weight: f64,
}

impl Pattern {
    /// Parses a WorldEdit pattern specification string.
    pub fn parse(input: &str) -> RegionResult<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(RegionEditError::Syntax("Pattern cannot be empty.".to_owned()));
        }

        let parts = split_top_level_commas(trimmed);
        let mut entries = Vec::with_capacity(parts.len());
        let mut total_weight = 0.0;

        for raw in parts {
            let item = raw.trim();
            if item.is_empty() {
                return Err(RegionEditError::Syntax(format!(
                    "Empty entry in pattern '{trimmed}'."
                )));
            }
            let (weight, body) = if let Some((pct, rest)) = item.split_once('%') {
                let w: f64 = pct.trim().parse().map_err(|_| {
                    RegionEditError::Syntax(format!("Invalid weight '{pct}' in pattern '{trimmed}'."))
                })?;
                if !w.is_finite() || w <= 0.0 {
                    return Err(RegionEditError::Syntax(format!(
                        "Pattern weight must be positive, got '{pct}'."
                    )));
                }
                (w, rest.trim())
            } else {
                (1.0, item)
            };

            if body.is_empty() {
                return Err(RegionEditError::Syntax(format!(
                    "Missing block name in pattern entry '{item}'."
                )));
            }

            let entry = if body.eq_ignore_ascii_case("#clipboard")
                || body.eq_ignore_ascii_case("#copy")
            {
                PatternEntry::Clipboard
            } else if body.starts_with('#') {
                return Err(RegionEditError::Syntax(format!(
                    "Unsupported pattern macro '{body}'."
                )));
            } else {
                PatternEntry::Block(normalize_block_state(body))
            };

            total_weight += weight;
            entries.push((weight, entry));
        }

        if entries.is_empty() || total_weight <= 0.0 {
            return Err(RegionEditError::Syntax(format!(
                "Invalid pattern '{trimmed}'."
            )));
        }

        Ok(Self {
            entries,
            total_weight,
        })
    }

    /// Returns all explicit block IDs referenced by this pattern (for disallowed-blocks checks).
    pub fn explicit_blocks(&self) -> Vec<&str> {
        self.entries
            .iter()
            .filter_map(|(_, e)| match e {
                PatternEntry::Block(s) => Some(base_block_id(s)),
                PatternEntry::Clipboard => None,
            })
            .collect()
    }

    /// Whether this pattern references `#clipboard`.
    pub fn uses_clipboard(&self) -> bool {
        self.entries
            .iter()
            .any(|(_, e)| matches!(e, PatternEntry::Clipboard))
    }

    /// Samples a concrete Minecraft block state string for `pos`.
    pub fn sample<R: Rng + ?Sized>(
        &self,
        pos: Vec3i,
        clipboard: Option<&Clipboard>,
        rng: &mut R,
    ) -> RegionResult<String> {
        let entry = if self.entries.len() == 1 {
            &self.entries[0].1
        } else {
            let mut pick = rng.random_range(0.0..self.total_weight);
            let mut chosen = &self.entries[self.entries.len() - 1].1;
            for (w, e) in &self.entries {
                if pick < *w {
                    chosen = e;
                    break;
                }
                pick -= *w;
            }
            chosen
        };

        match entry {
            PatternEntry::Block(s) => Ok(s.clone()),
            PatternEntry::Clipboard => {
                let cb = clipboard.ok_or_else(|| {
                    RegionEditError::Clipboard(
                        "Pattern '#clipboard' requires a non-empty clipboard (use //copy first)."
                            .to_owned(),
                    )
                })?;
                Ok(cb.sample_tiled(pos).unwrap_or("minecraft:air").to_owned())
            }
        }
    }

    /// Deterministic preview of all entries and their normalized weights.
    pub fn entries(&self) -> &[(f64, PatternEntry)] {
        &self.entries
    }
}

/// Atomic mask condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MaskAtom {
    /// Matches a base block ID (`minecraft:stone`) and optional exact `[k=v,...]` properties.
    Block {
        /// Base block identifier with namespace.
        id: String,
        /// Optional exact property requirements.
        props: Vec<(String, String)>,
    },
    /// Matches any non-air block (`#existing`).
    Existing,
    /// Matches air blocks (`#air`).
    Air,
    /// Matches solid structural blocks (`#solid`).
    Solid,
    /// Matches water or lava (`#liquid`).
    Liquid,
}

impl MaskAtom {
    fn matches(&self, state_text: &str) -> bool {
        let (raw_id, raw_props) = split_state_parts(state_text);
        let id = normalize_id(raw_id);
        match self {
            Self::Block { id: target, props } => {
                if &id != target {
                    return false;
                }
                if props.is_empty() {
                    return true;
                }
                props.iter().all(|(k, v)| {
                    raw_props
                        .iter()
                        .any(|(rk, rv)| rk == k && rv == v)
                })
            }
            Self::Air => is_air_id(&id),
            Self::Existing => !is_air_id(&id),
            Self::Liquid => matches!(
                id.as_str(),
                "minecraft:water" | "minecraft:lava" | "minecraft:flowing_water" | "minecraft:flowing_lava"
            ),
            Self::Solid => is_solid_id(&id),
        }
    }
}

/// Parsed WorldEdit mask supporting negation (`!`) and comma-separated alternatives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    negated: bool,
    atoms: Vec<MaskAtom>,
}

impl Mask {
    /// Parses a WorldEdit mask specification string (e.g. `stone`, `!air`, `dirt,grass_block`, `#solid`).
    pub fn parse(input: &str) -> RegionResult<Self> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(RegionEditError::Syntax("Mask cannot be empty.".to_owned()));
        }
        let (negated, body) = match trimmed.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, trimmed),
        };
        if body.is_empty() {
            return Err(RegionEditError::Syntax(
                "Negated mask '!' cannot be empty.".to_owned(),
            ));
        }

        let parts = split_top_level_commas(body);
        let mut atoms = Vec::with_capacity(parts.len());
        for part in parts {
            let token = part.trim();
            if token.is_empty() {
                return Err(RegionEditError::Syntax(format!(
                    "Empty entry in mask '{trimmed}'."
                )));
            }
            let atom = match token.to_ascii_lowercase().as_str() {
                "#air" => MaskAtom::Air,
                "#existing" => MaskAtom::Existing,
                "#solid" => MaskAtom::Solid,
                "#liquid" => MaskAtom::Liquid,
                other if other.starts_with('#') => {
                    return Err(RegionEditError::Syntax(format!(
                        "Unsupported mask macro '{other}'."
                    )));
                }
                _ => {
                    let (raw_id, props) = split_state_parts(token);
                    MaskAtom::Block {
                        id: normalize_id(raw_id),
                        props,
                    }
                }
            };
            atoms.push(atom);
        }

        Ok(Self { negated, atoms })
    }

    /// Evaluates whether `state_text` matches this mask.
    pub fn matches(&self, state_text: &str) -> bool {
        let matched = self.atoms.iter().any(|a| a.matches(state_text));
        if self.negated { !matched } else { matched }
    }
}

/// Normalizes a block state string so its base identifier has `minecraft:` and lowercase keys.
pub fn normalize_block_state(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((base, rest)) = trimmed.split_once('[') {
        let norm_base = normalize_id(base);
        let props = rest.trim_end_matches(']').trim().to_ascii_lowercase();
        format!("{norm_base}[{props}]")
    } else {
        normalize_id(trimmed)
    }
}

/// Returns `true` for Minecraft air variants (`air`, `cave_air`, `void_air`).
pub fn is_air_id(state_or_id: &str) -> bool {
    let base = base_block_id(state_or_id);
    let short = base.strip_prefix("minecraft:").unwrap_or(base);
    matches!(short, "air" | "cave_air" | "void_air")
}

/// Heuristic solidity check for `#solid` mask matching common non-solid blocks.
pub fn is_solid_id(state_or_id: &str) -> bool {
    let id = normalize_id(base_block_id(state_or_id));
    if is_air_id(&id) {
        return false;
    }
    let short = id.strip_prefix("minecraft:").unwrap_or(&id);
    if matches!(
        short,
        "water"
            | "lava"
            | "flowing_water"
            | "flowing_lava"
            | "fire"
            | "soul_fire"
            | "short_grass"
            | "tall_grass"
            | "fern"
            | "large_fern"
            | "dead_bush"
            | "snow"
            | "cobweb"
            | "vine"
            | "glow_lichen"
            | "sugar_cane"
            | "wheat"
            | "carrots"
            | "potatoes"
            | "beetroots"
            | "torch"
            | "wall_torch"
            | "soul_torch"
            | "soul_wall_torch"
            | "redstone_torch"
            | "redstone_wall_torch"
            | "redstone_wire"
            | "lever"
            | "rail"
            | "powered_rail"
            | "detector_rail"
            | "activator_rail"
            | "tripwire"
            | "tripwire_hook"
            | "ladder"
            | "scaffolding"
            | "kelp"
            | "kelp_plant"
            | "seagrass"
            | "tall_seagrass"
            | "dandelion"
            | "poppy"
            | "blue_orchid"
            | "allium"
            | "azure_bluet"
            | "oxeye_daisy"
            | "cornflower"
            | "lily_of_the_valley"
            | "sunflower"
            | "lilac"
            | "rose_bush"
            | "peony"
            | "brown_mushroom"
            | "red_mushroom"
            | "barrier"
            | "light"
            | "structure_void"
    ) {
        return false;
    }
    !(short.ends_with("_sapling")
        || short.ends_with("_carpet")
        || short.ends_with("_button")
        || short.ends_with("_pressure_plate")
        || short.ends_with("_sign")
        || short.ends_with("_wall_sign")
        || short.ends_with("_hanging_sign")
        || short.ends_with("_banner")
        || short.ends_with("_tulip"))
}

/// Splits a string on commas outside `[...]` block state brackets.
fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in input.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
}

fn split_state_parts(raw: &str) -> (&str, Vec<(String, String)>) {
    let Some((base, rest)) = raw.split_once('[') else {
        return (raw.trim(), Vec::new());
    };
    let props = rest
        .trim_end_matches(']')
        .split(',')
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase()))
        })
        .collect();
    (base.trim(), props)
}
