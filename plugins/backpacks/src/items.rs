//! Native Soulshale 1.3 item tagging (PDC / `custom_data` component) for backpacks.

use soulshale_plugin::abi::data_type;
use soulshale_plugin::{ItemMeta, ItemStack, Profile};

use crate::config::{BackpackTierConfig, LoadedBundle};
use crate::text::to_text;

/// Persistent data key storing the unique backpack UUID string.
pub const PDC_KEY_UUID: &str = "backpackplus:backpack_uuid";

/// Persistent data key storing the backpack tier integer (`i32`).
pub const PDC_KEY_TIER: &str = "backpackplus:backpack_tier";

/// Persistent data key storing the backpack owner UUID string.
pub const PDC_KEY_OWNER: &str = "backpackplus:backpack_owner";

/// Metadata extracted from a backpack [`ItemStack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackpackItemTag {
    /// Unique backpack UUID.
    pub backpack_uuid: String,
    /// Backpack tier ID.
    pub tier: i32,
    /// Optional owner UUID string.
    pub owner_uuid: String,
}

/// Builds a native backpack [`ItemStack`] tagged with `backpack_uuid`, `tier`, and optional `owner_uuid`.
pub fn build_backpack_item(
    bundle: &LoadedBundle,
    tier: &BackpackTierConfig,
    backpack_uuid: &str,
    owner_uuid: &str,
    owner_name: Option<&str>,
    slot_summary: &[(String, u32)],
) -> Option<ItemStack> {
    let use_skull = bundle.use_skulls_backpack || tier.is_skull;
    let stack = if use_skull && !tier.skull_hash.is_empty() {
        ItemStack::of("minecraft:player_head", 1)
    } else {
        ItemStack::of(&tier.material, 1)
    }
    .or_else(|_| ItemStack::of("minecraft:brown_dye", 1))
    .ok()?;

    let mut meta = ItemMeta::new().name(to_text(&tier.display_name));

    if use_skull && !tier.skull_hash.is_empty() {
        let profile = Profile::textures(&tier.skull_hash);
        meta = meta.profile(&profile);
    } else if tier.custom_model_id > 0 {
        meta = meta.custom_model_data(tier.custom_model_id as f32);
    }

    let mut lore = Vec::new();
    for line in &tier.description {
        let rendered = line.replace(
            "<backpack_owner>",
            owner_name.unwrap_or("Unowned"),
        );
        lore.push(to_text(&rendered));
    }
    lore.push(to_text(&format!(
        "<dark_gray>▪ <gray>Tier: <yellow>{} <dark_gray>(<gray>{} slots<dark_gray>)",
        tier.id, tier.size
    )));
    if !owner_uuid.is_empty() {
        let label = owner_name.unwrap_or(owner_uuid);
        lore.push(to_text(&format!(
            "<dark_gray>▪ <gray>Owner: <aqua>{label}"
        )));
    }
    if tier.show_content && !slot_summary.is_empty() {
        lore.push(to_text(" "));
        for (name, count) in slot_summary.iter().take(6) {
            lore.push(to_text(&format!("<#f9c100>{count}x <#dadada>{name}")));
        }
        if slot_summary.len() > 6 {
            lore.push(to_text(&format!(
                "<gray>... and {} more",
                slot_summary.len() - 6
            )));
        }
    }
    meta = meta.lore(lore);

    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }

    let _ = stack.set_data(PDC_KEY_UUID, data_type::STRING, backpack_uuid.as_bytes());
    let _ = stack.set_data(PDC_KEY_TIER, data_type::INT, &tier.id.to_le_bytes());
    if !owner_uuid.is_empty() {
        let _ = stack.set_data(PDC_KEY_OWNER, data_type::STRING, owner_uuid.as_bytes());
    }

    Some(stack)
}

/// Reads backpack PDC tags from an [`ItemStack`], returning `None` if it is not a backpack.
#[must_use]
pub fn read_backpack_tag(stack: &ItemStack) -> Option<BackpackItemTag> {
    if stack.is_empty() {
        return None;
    }
    let (uuid_kind, uuid_bytes) = stack.data(PDC_KEY_UUID).ok()??;
    if uuid_kind != data_type::STRING {
        return None;
    }
    let backpack_uuid = String::from_utf8(uuid_bytes).ok()?;
    if backpack_uuid.trim().is_empty() {
        return None;
    }

    let tier = stack
        .data(PDC_KEY_TIER)
        .ok()
        .flatten()
        .and_then(|(k, b)| {
            if k == data_type::INT && b.len() == 4 {
                Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            } else {
                None
            }
        })
        .unwrap_or(1);

    let owner_uuid = stack
        .data(PDC_KEY_OWNER)
        .ok()
        .flatten()
        .and_then(|(k, b)| {
            if k == data_type::STRING {
                String::from_utf8(b).ok()
            } else {
                None
            }
        })
        .unwrap_or_default();

    Some(BackpackItemTag {
        backpack_uuid,
        tier,
        owner_uuid,
    })
}

/// Returns `true` if the given [`ItemStack`] carries a valid backpack UUID tag.
#[must_use]
pub fn is_backpack_item(stack: &ItemStack) -> bool {
    read_backpack_tag(stack).is_some()
}

/// Builds a navigation/filler GUI button item.
pub fn build_nav_item(material: &str, name: &str, custom_model_id: i32) -> Option<ItemStack> {
    let stack = ItemStack::of(material, 1)
        .or_else(|_| ItemStack::of("minecraft:black_stained_glass_pane", 1))
        .ok()?;
    let mut meta = ItemMeta::new().name(to_text(name));
    if custom_model_id > 0 {
        meta = meta.custom_model_data(custom_model_id as f32);
    }
    for (comp_name, comp_snbt) in meta.components() {
        let _ = stack.set_component(&comp_name, &comp_snbt);
    }
    Some(stack)
}
