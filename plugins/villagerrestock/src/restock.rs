//! Pure restock, filtering, and offer mutation logic for `villagerrestock`.
//!
//! Separated from Soulshale FFI/runtime code so every rule can be unit-tested cleanly.

use crate::config::{InstantRestockConfig, normalize_key};

/// Vanilla sentinel `maxUses` representing effectively infinite trades (matches InstantRestock).
pub const UNLIMITED_MAX_USES: i32 = i32::MAX / 2;

/// Entity key for a standard villager.
pub const ENTITY_VILLAGER: &str = "minecraft:villager";
/// Entity key for a wandering trader.
pub const ENTITY_WANDERING_TRADER: &str = "minecraft:wandering_trader";

/// Subset of a merchant offer mutated by restock logic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfferState {
    /// How many times the offer has been used since last restock.
    pub uses: i32,
    /// Maximum uses before the offer locks.
    pub max_uses: i32,
    /// Demand value controlling dynamic price increases.
    pub demand: i32,
    /// Reputation/effect price adjustment.
    pub special_price: i32,
}

/// Reason a merchant entity was skipped by restock logic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// `uninstallMode` is enabled in `config.json`.
    UninstallMode,
    /// Entity is neither a villager nor a wandering trader.
    NotAMerchant,
    /// Entity is a wandering trader and `allowTravellingMerchants` is `false`.
    TravellingMerchantDisabled,
    /// Entity's world is listed in `worldBlacklist`.
    BlacklistedWorld,
    /// Villager's profession is listed in `villagerBlacklist`.
    BlacklistedProfession,
    /// Entity is currently within `cooldownMs`.
    OnCooldown,
}

/// Returns `true` if `entity_key` is a villager (with or without `minecraft:` prefix).
#[must_use]
pub fn is_villager(entity_key: &str) -> bool {
    normalize_key(entity_key) == "villager"
}

/// Returns `true` if `entity_key` is a wandering trader (with or without `minecraft:` prefix).
#[must_use]
pub fn is_wandering_trader(entity_key: &str) -> bool {
    normalize_key(entity_key) == "wandering_trader"
}

/// Checks whether a merchant with the given entity key, optional profession, and optional world
/// should be restocked under `cfg`.
pub fn evaluate_eligibility(
    cfg: &InstantRestockConfig,
    entity_key: &str,
    profession: Option<&str>,
    world_key: Option<&str>,
) -> Result<(), SkipReason> {
    if cfg.uninstall_mode {
        return Err(SkipReason::UninstallMode);
    }

    let villager = is_villager(entity_key);
    let trader = is_wandering_trader(entity_key);

    if !villager && !trader {
        return Err(SkipReason::NotAMerchant);
    }

    if trader && !cfg.allow_travelling_merchants {
        return Err(SkipReason::TravellingMerchantDisabled);
    }

    if let Some(world) = world_key {
        let norm_world = normalize_key(world);
        if cfg
            .world_blacklist
            .iter()
            .any(|entry| normalize_key(entry) == norm_world)
        {
            return Err(SkipReason::BlacklistedWorld);
        }
    }

    if villager && let Some(prof) = profession {
        let norm_prof = normalize_key(prof);
        if !norm_prof.is_empty()
            && cfg
                .villager_blacklist
                .iter()
                .any(|entry| normalize_key(entry) == norm_prof)
        {
            return Err(SkipReason::BlacklistedProfession);
        }
    }

    Ok(())
}

/// Applies InstantRestock rules to a single offer state.
///
/// Returns `true` if any field changed.
pub fn apply_offer_restock(cfg: &InstantRestockConfig, offer: &mut OfferState) -> bool {
    let mut changed = false;

    if cfg.max_trades > 0 {
        if offer.max_uses != cfg.max_trades {
            offer.max_uses = cfg.max_trades;
            changed = true;
        }
    } else if offer.uses != 0 {
        offer.uses = 0;
        changed = true;
    }

    if cfg.disable_price_penalty && offer.demand != 0 {
        offer.demand = 0;
        changed = true;
    }

    changed
}

/// Extracts a villager's profession ID from its entity SNBT dump (e.g. `VillagerData:{profession:"minecraft:librarian"}`).
#[must_use]
pub fn extract_profession_from_snbt(snbt: &str) -> Option<String> {
    let marker = "profession:";
    let idx = snbt.find(marker)?;
    let rest = snbt[idx + marker.len()..].trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        let end = stripped.find('"')?;
        return Some(stripped[..end].to_owned());
    }
    if let Some(stripped) = rest.strip_prefix('\'') {
        let end = stripped.find('\'')?;
        return Some(stripped[..end].to_owned());
    }
    let end = rest
        .find([',', '}', ' ', '\n', '\r', '\t'])
        .unwrap_or(rest.len());
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Applies an SNBT override for a trade offer in `VILLAGER_REPLENISH_TRADE` / `PLAYER_TRADE`.
///
/// inspired by integer fields like `uses:<n>`, `maxUses:<n>`, and optionally `demand:<n>` when
/// `disablePricePenalty` is enabled. Returns `Some(updated_snbt)` only when a change was made.
#[must_use]
pub fn rewrite_offer_snbt(cfg: &InstantRestockConfig, snbt: &str) -> Option<String> {
    let mut updated = snbt.to_owned();
    let mut changed = false;

    if cfg.max_trades > 0 {
        if let Some(next) = replace_snbt_int_field(&updated, "maxUses", cfg.max_trades) {
            updated = next;
            changed = true;
        }
    } else if let Some(next) = replace_snbt_int_field(&updated, "uses", 0) {
        updated = next;
        changed = true;
    }

    if cfg.disable_price_penalty
        && let Some(next) = replace_snbt_int_field(&updated, "demand", 0)
    {
        updated = next;
        changed = true;
    }

    changed.then_some(updated)
}

fn replace_snbt_int_field(snbt: &str, field: &str, new_value: i32) -> Option<String> {
    let needle = format!("{field}:");
    let start = find_snbt_key(snbt, &needle)?;
    let value_start = start + needle.len();
    let rest = &snbt[value_start..];
    let digits_start = rest.len() - rest.trim_start().len();
    let num_slice = &rest[digits_start..];
    let num_len = num_slice
        .bytes()
        .take_while(|b| b.is_ascii_digit() || *b == b'-')
        .count();
    if num_len == 0 {
        return None;
    }
    let current = &num_slice[..num_len];
    let target = new_value.to_string();
    if current == target {
        return None;
    }
    let replace_start = value_start + digits_start;
    let replace_end = replace_start + num_len;
    let mut out = String::with_capacity(snbt.len() + target.len());
    out.push_str(&snbt[..replace_start]);
    out.push_str(&target);
    out.push_str(&snbt[replace_end..]);
    Some(out)
}

fn find_snbt_key(snbt: &str, needle: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = snbt[offset..].find(needle) {
        let pos = offset + rel;
        let boundary_ok = pos == 0
            || snbt.as_bytes()[..pos]
                .last()
                .is_some_and(|b| matches!(b, b'{' | b',' | b' ' | b'\t' | b'\n' | b'\r'));
        if boundary_ok {
            return Some(pos);
        }
        offset = pos + needle.len();
    }
    None
}
