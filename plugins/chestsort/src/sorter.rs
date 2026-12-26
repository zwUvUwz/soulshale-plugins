//! Core ChestSort sorting algorithm: stack merging + category priority + configurable tiebreakers.
//!
//! Pure, side-effect-free logic tested independently of the Soulshale runtime.

use std::cmp::Ordering;

use crate::categories::{CategoryRegistry, normalize_material_id};
use crate::config::SortKeyToken;

/// Known Minecraft dye colors ordered matching vanilla/ChestSort convention.
const COLORS: &[&str] = &[
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// Abstract representation of a sortable inventory item slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortItem<T> {
    /// Opaque payload (e.g. Soulshale `ItemStack` handle or SNBT).
    pub payload: T,
    /// Normalized material id without `minecraft:` prefix (e.g. `"diamond_sword"`).
    pub material_id: String,
    /// Current stack count.
    pub count: u32,
    /// Maximum stack size for this item.
    pub max_stack: u32,
    /// Optional custom anvil display name (plain text).
    pub custom_name: String,
    /// Optional lore text joined for tiebreaking.
    pub lore: String,
    /// Damage/durability value (0 = pristine).
    pub damage: i32,
    /// Whether this item represents a placeable block.
    pub is_block: bool,
    /// Merge compatibility key: items may merge only when `(material_id, merge_key)` match.
    pub merge_key: String,
}

impl<T> SortItem<T> {
    /// Creates a simple [`SortItem`] with sensible defaults.
    #[must_use]
    pub fn simple(payload: T, material_id: &str, count: u32, max_stack: u32) -> Self {
        let normalized = normalize_material_id(material_id);
        let is_block = guess_is_block(&normalized);
        Self {
            payload,
            material_id: normalized,
            count,
            max_stack: max_stack.max(1),
            custom_name: String::new(),
            lore: String::new(),
            damage: 0,
            is_block,
            merge_key: String::new(),
        }
    }
}

/// Merges compatible partial stacks and sorts the resulting list according to `method` and
/// `categories`, breaking remaining ties by damage (ascending) then stack count (descending).
#[must_use]
pub fn merge_and_sort<T: Clone>(
    items: Vec<SortItem<T>>,
    categories: &CategoryRegistry,
    method: &[SortKeyToken],
) -> Vec<SortItem<T>> {
    let mut merged = merge_stacks(items);
    merged.sort_by(|a, b| compare_items(a, b, categories, method));
    merged
}

/// Merges stacks sharing `(material_id, merge_key)` up to `max_stack`.
#[must_use]
pub fn merge_stacks<T: Clone>(items: Vec<SortItem<T>>) -> Vec<SortItem<T>> {
    let mut out: Vec<SortItem<T>> = Vec::with_capacity(items.len());
    for mut incoming in items {
        if incoming.count == 0 {
            continue;
        }
        if incoming.max_stack > 1 {
            for existing in &mut out {
                if incoming.count == 0 {
                    break;
                }
                if existing.count >= existing.max_stack {
                    continue;
                }
                if existing.material_id == incoming.material_id
                    && existing.merge_key == incoming.merge_key
                    && existing.custom_name == incoming.custom_name
                    && existing.lore == incoming.lore
                    && existing.damage == incoming.damage
                {
                    let space = existing.max_stack.saturating_sub(existing.count);
                    let transfer = space.min(incoming.count);
                    existing.count += transfer;
                    incoming.count -= transfer;
                }
            }
        }
        while incoming.count > 0 {
            let take = incoming.count.min(incoming.max_stack);
            let mut chunk = incoming.clone();
            chunk.count = take;
            out.push(chunk);
            incoming.count -= take;
        }
    }
    out
}

/// Compares two [`SortItem`] values according to `method` and `categories`.
#[must_use]
pub fn compare_items<T>(
    a: &SortItem<T>,
    b: &SortItem<T>,
    categories: &CategoryRegistry,
    method: &[SortKeyToken],
) -> Ordering {
    let cat_a = categories.find(&a.material_id);
    let cat_b = categories.find(&b.material_id);

    for token in method {
        let ord = match token {
            SortKeyToken::Category => {
                let ka = cat_a.as_ref().map_or((u32::MAX, ""), |c| (c.weight, c.name.as_str()));
                let kb = cat_b.as_ref().map_or((u32::MAX, ""), |c| (c.weight, c.name.as_str()));
                ka.cmp(&kb)
            }
            SortKeyToken::KeepCategoryOrder => match (&cat_a, &cat_b) {
                (Some(ca), Some(cb)) if ca.name == cb.name => ca.line_index.cmp(&cb.line_index),
                _ => Ordering::Equal,
            },
            SortKeyToken::ItemsFirst => a.is_block.cmp(&b.is_block),
            SortKeyToken::BlocksFirst => b.is_block.cmp(&a.is_block),
            SortKeyToken::Tier => material_tier(&a.material_id).cmp(&material_tier(&b.material_id)),
            SortKeyToken::Name => {
                strip_color_prefix(&a.material_id).cmp(strip_color_prefix(&b.material_id))
            }
            SortKeyToken::Color => extract_color_index(&a.material_id)
                .cmp(&extract_color_index(&b.material_id)),
            SortKeyToken::CustomName => a.custom_name.cmp(&b.custom_name),
            SortKeyToken::Lore => a.lore.cmp(&b.lore),
        };
        if ord != Ordering::Equal {
            // Respect sticky=true categories even if {keepCategoryOrder} isn't explicitly listed.
            return ord;
        }
        if matches!(token, SortKeyToken::Category)
            && let (Some(ca), Some(cb)) = (&cat_a, &cat_b)
            && ca.name == cb.name
            && ca.sticky
            && ca.line_index != cb.line_index
        {
            return ca.line_index.cmp(&cb.line_index);
        }
    }

    a.material_id
        .cmp(&b.material_id)
        .then_with(|| a.damage.cmp(&b.damage))
        .then_with(|| b.count.cmp(&a.count))
}

/// Extracts the dye color index if the material starts with `<color>_` (e.g. `light_blue_wool`).
#[must_use]
pub fn extract_color_index(material_id: &str) -> (u8, usize) {
    let norm = normalize_material_id(material_id);
    for (idx, color) in COLORS.iter().enumerate() {
        if let Some(rest) = norm.strip_prefix(color)
            && rest.starts_with('_')
        {
            return (0, idx);
        }
    }
    (1, usize::MAX)
}

/// Strips a leading dye color prefix (e.g. `red_wool` -> `wool`) for color-grouped name sorting.
#[must_use]
pub fn strip_color_prefix(material_id: &str) -> &str {
    for color in COLORS {
        if let Some(rest) = material_id.strip_prefix(color)
            && let Some(stripped) = rest.strip_prefix('_')
        {
            return stripped;
        }
    }
    material_id
}

/// Tier rank matching ChestSort's `{tier}` token: netherite -> diamond -> gold -> iron -> stone -> wood -> other.
#[must_use]
pub fn material_tier(material_id: &str) -> u8 {
    let norm = normalize_material_id(material_id);
    if norm.starts_with("netherite_") {
        0
    } else if norm.starts_with("diamond_") {
        1
    } else if norm.starts_with("golden_") || norm.starts_with("gold_") {
        2
    } else if norm.starts_with("iron_") {
        3
    } else if norm.starts_with("stone_") {
        4
    } else if norm.starts_with("wooden_") || norm.starts_with("wood_") {
        5
    } else if norm.starts_with("leather_") {
        6
    } else if norm.starts_with("chainmail_") {
        7
    } else {
        8
    }
}

/// Lightweight heuristic distinguishing common blocks from items when host metadata is unavailable.
#[must_use]
pub fn guess_is_block(material_id: &str) -> bool {
    const BLOCK_SUFFIXES: &[&str] = &[
        "_block",
        "_planks",
        "_log",
        "_wood",
        "_leaves",
        "_slab",
        "_stairs",
        "_fence",
        "_fence_gate",
        "_trapdoor",
        "_door",
        "_wall",
        "_wool",
        "_carpet",
        "_terracotta",
        "_concrete",
        "_glass",
        "_pane",
        "_ore",
        "_bricks",
        "_sandstone",
        "_coral",
        "_pressure_plate",
        "_button",
        "_sapling",
        "_lantern",
        "_torch",
        "_bed",
        "_banner",
        "_shulker_box",
    ];
    const BLOCK_EXACT: &[&str] = &[
        "stone",
        "cobblestone",
        "dirt",
        "grass_block",
        "sand",
        "gravel",
        "obsidian",
        "netherrack",
        "chest",
        "trapped_chest",
        "ender_chest",
        "barrel",
        "crafting_table",
        "furnace",
        "blast_furnace",
        "smoker",
        "hopper",
        "dropper",
        "dispenser",
        "observer",
        "piston",
        "sticky_piston",
        "tnt",
        "lever",
        "beacon",
        "enchanting_table",
        "brewing_stand",
        "cauldron",
        "anvil",
        "bookshelf",
        "glowstone",
        "sea_lantern",
        "hay_block",
        "pumpkin",
        "carved_pumpkin",
        "melon",
        "cactus",
    ];
    if BLOCK_EXACT.contains(&material_id) {
        return true;
    }
    BLOCK_SUFFIXES.iter().any(|s| material_id.ends_with(s))
}
