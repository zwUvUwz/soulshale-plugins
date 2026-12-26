//! Physical coin item creation, persistent NBT/PDC metadata tagging, and world spawning.

use soulshale_plugin::abi::{self, Vec3, WorldHandle};
use soulshale_plugin::{
    Ctx, DataHolder, Error, ItemMeta, ItemStack, Key, Profile, Result, Uuid, raw,
};

use crate::config::{COIN_SKULL_UUID, CoinsConfig};
use crate::locale::{Locale, format_template};

/// Persistent data key marking any coin item created by `mobcoins`.
pub const PDC_MARKER: &str = "mobcoins:coin_marker";
/// Persistent data key storing the monetary value (`f64`) of a single coin item.
pub const PDC_WORTH: &str = "mobcoins:coin_worth";
/// Persistent data key storing the [`CoinKind`] byte (`0` = dropped, `1` = withdrawn).
pub const PDC_KIND: &str = "mobcoins:coin_kind";
/// Persistent data key storing a random `i64` nonce when `stack-coins` is disabled.
pub const PDC_RANDOM: &str = "mobcoins:coin_random";

/// Compact binary magic prefix used in round-trip payload serialization tests/helpers.
const TAG_MAGIC: &[u8; 4] = b"MBC1";

/// Origin category of a physical coin item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CoinKind {
    /// Dropped by a mob, player death, mined block, or `/coins drop`.
    Dropped = 0,
    /// Created by `/withdraw`.
    Withdrawn = 1,
}

impl CoinKind {
    /// Converts a raw byte stored in PDC into a [`CoinKind`].
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Dropped),
            1 => Some(Self::Withdrawn),
            _ => None,
        }
    }

    /// Converts this kind into the PDC byte representation.
    pub fn as_byte(self) -> i8 {
        self as i8
    }
}

/// Decoded coin metadata attached to a physical [`ItemStack`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoinMetadata {
    /// Monetary worth of **one** item in the stack.
    pub worth: f64,
    /// Dropped vs withdrawn coin origin.
    pub kind: CoinKind,
    /// Optional anti-stacking nonce.
    pub nonce: Option<i64>,
}

impl CoinMetadata {
    /// Creates new valid coin metadata.
    pub fn new(worth: f64, kind: CoinKind, nonce: Option<i64>) -> Self {
        Self { worth, kind, nonce }
    }

    /// Total monetary value represented by `stack_count` items carrying this metadata.
    pub fn total_value(&self, stack_count: u32) -> f64 {
        let total = self.worth * f64::from(stack_count);
        if total.is_finite() && total > 0.0 {
            total
        } else {
            0.0
        }
    }

    /// Encodes coin metadata into a deterministic binary tag payload.
    pub fn encode_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(22);
        out.extend_from_slice(TAG_MAGIC);
        out.push(self.kind as u8);
        out.extend_from_slice(&self.worth.to_le_bytes());
        match self.nonce {
            Some(n) => {
                out.push(1);
                out.extend_from_slice(&n.to_le_bytes());
            }
            None => out.push(0),
        }
        out
    }

    /// Decodes a binary tag payload produced by [`Self::encode_bytes`].
    pub fn decode_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 14 || &bytes[0..4] != TAG_MAGIC {
            return None;
        }
        let kind = CoinKind::from_byte(bytes[4])?;
        let worth = f64::from_le_bytes(bytes[5..13].try_into().ok()?);
        if !worth.is_finite() || worth < 0.0 {
            return None;
        }
        let has_nonce = bytes[13];
        let nonce = match has_nonce {
            0 => None,
            1 => {
                if bytes.len() < 22 {
                    return None;
                }
                Some(i64::from_le_bytes(bytes[14..22].try_into().ok()?))
            }
            _ => return None,
        };
        Some(Self { worth, kind, nonce })
    }
}

/// Writes coin persistent data tags onto an owned [`ItemStack`].
pub fn write_coin_tags(stack: &ItemStack, meta: CoinMetadata) -> Result<()> {
    stack.put_data(PDC_MARKER, 1i8)?;
    stack.put_data(PDC_WORTH, meta.worth)?;
    stack.put_data(PDC_KIND, meta.kind.as_byte())?;
    if let Some(nonce) = meta.nonce {
        stack.put_data(PDC_RANDOM, nonce)?;
    }
    Ok(())
}

/// Reads coin metadata directly from an ABI item stack handle without cloning the stack.
pub fn read_coin_tags_handle(handle: abi::ItemStack) -> Option<CoinMetadata> {
    if handle == abi::item_stack::EMPTY {
        return None;
    }
    let worth = read_data_f64(handle, PDC_WORTH)?;
    if !worth.is_finite() || worth <= 0.0 {
        return None;
    }
    // Marker check confirms this item was minted by `mobcoins` (fallback: presence of worth+kind).
    let kind_byte = read_data_i8(handle, PDC_KIND).unwrap_or(0);
    let kind = CoinKind::from_byte(kind_byte as u8)?;
    let has_marker = read_data_i8(handle, PDC_MARKER).is_some_and(|v| v != 0);
    if !has_marker && read_data_i8(handle, PDC_KIND).is_none() {
        return None;
    }
    let nonce = read_data_i64(handle, PDC_RANDOM);
    Some(CoinMetadata { worth, kind, nonce })
}

/// Fast predicate checking whether an item handle is a `mobcoins` coin.
pub fn is_coin_handle(handle: abi::ItemStack) -> bool {
    if handle == abi::item_stack::EMPTY {
        return false;
    }
    read_data_i8(handle, PDC_MARKER).is_some_and(|v| v != 0)
        || read_data_f64(handle, PDC_WORTH).is_some_and(|v| v.is_finite() && v > 0.0)
}

/// Builds a physical coin [`ItemStack`] honoring `coin-item`, `skull-texture`,
/// `custom-model-data`, `enchanted-coin`, and formatted display name.
pub fn build_coin_stack(
    cfg: &CoinsConfig,
    _locale: &Locale,
    worth: f64,
    count: u32,
    kind: CoinKind,
    nonce: Option<i64>,
) -> Result<ItemStack> {
    let safe_count = count.max(1);
    let use_skull = !cfg.skull_texture.trim().is_empty();
    let item_id = if use_skull {
        "minecraft:player_head"
    } else {
        cfg.coin_item.as_str()
    };

    let stack = ItemStack::of(item_id, safe_count)
        .or_else(|_| ItemStack::of("minecraft:sunflower", safe_count))?;

    let formatted_amount = cfg.format_money(worth);
    let name_template = match kind {
        CoinKind::Dropped => cfg.dropped_coin_name.as_str(),
        CoinKind::Withdrawn => {
            if (worth - 1.0).abs() < 1e-9 {
                cfg.withdrawn_coin_names.singular.as_str()
            } else {
                cfg.withdrawn_coin_names.plural.as_str()
            }
        }
    };
    let display_name = format_template(
        name_template,
        &[
            ("amount", &formatted_amount),
            ("currency", &cfg.currency_symbol),
        ],
    );

    let mut meta = ItemMeta::new().name(display_name);
    if use_skull {
        let skull_uuid: Uuid = abi_support::ffi::uuid_from_bytes(COIN_SKULL_UUID.to_be_bytes());
        meta = meta.profile(
            &Profile::textures(cfg.skull_texture.trim())
                .with_id(skull_uuid)
                .with_name("Coin"),
        );
    } else {
        if cfg.enchanted_coin {
            meta = meta.glint(true);
        }
        if cfg.custom_model_data > 0 {
            meta = meta.custom_model_data(cfg.custom_model_data as f32);
        }
    }

    stack.apply(&meta)?;
    write_coin_tags(&stack, CoinMetadata::new(worth, kind, nonce))?;
    Ok(stack)
}

/// Spawns a physical coin item entity into `world` at `pos` with optional random velocity jitter.
pub fn spawn_coin_entity(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    pos: Vec3,
    stack: &ItemStack,
    motion: Option<Vec3>,
) -> Result<Uuid> {
    let item_key = Key::of("minecraft:item")?;
    let stack_snbt = stack.to_snbt()?;
    let entity_nbt = format!("{{Item:{stack_snbt},PickupDelay:10s}}");
    let uuid = ctx.world(world).spawn(item_key, pos, 0.0, 0.0, &entity_nbt)?;
    if let Some(vel) = motion {
        let _ = ctx.entity(uuid).set_velocity(vel);
    }
    Ok(uuid)
}

/// Clears a lent/mutable item stack handle (e.g. crafting or anvil output).
pub fn clear_item_handle(handle: abi::ItemStack) -> Result<()> {
    if handle == abi::item_stack::EMPTY {
        return Ok(());
    }
    raw::items::set_count(handle, 0)
}

fn read_data_i8(handle: abi::ItemStack, key: &str) -> Option<i8> {
    let mut found = None;
    let _ = raw::items::data(handle, key, &mut |v| {
        if v.kind == abi::data_type::BYTE {
            // SAFETY: host lends bytes for the duration of the callback.
            let slice = unsafe { v.bytes.as_slice() };
            if slice.len() == 1 {
                found = Some(slice[0] as i8);
            }
        }
    });
    found
}

fn read_data_i64(handle: abi::ItemStack, key: &str) -> Option<i64> {
    let mut found = None;
    let _ = raw::items::data(handle, key, &mut |v| {
        if v.kind == abi::data_type::LONG {
            // SAFETY: host lends bytes for the duration of the callback.
            let slice = unsafe { v.bytes.as_slice() };
            if let Ok(arr) = slice.try_into() {
                found = Some(i64::from_le_bytes(arr));
            }
        }
    });
    found
}

fn read_data_f64(handle: abi::ItemStack, key: &str) -> Option<f64> {
    let mut found = None;
    let _ = raw::items::data(handle, key, &mut |v| {
        if v.kind == abi::data_type::DOUBLE {
            // SAFETY: host lends bytes for the duration of the callback.
            let slice = unsafe { v.bytes.as_slice() };
            if let Ok(arr) = slice.try_into() {
                found = Some(f64::from_le_bytes(arr));
            }
        }
    });
    found
}

/// Converts a host [`soulshale_plugin::Error`] check helper without panicking.
#[allow(dead_code)]
pub fn err_msg(msg: impl Into<String>) -> Error {
    Error::msg(msg)
}
