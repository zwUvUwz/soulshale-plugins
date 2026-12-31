//! `customfishing` — native Rust custom fishing plugin for Soulshale integrated with `nieko`
//! seasons (`%nieko_season%`), `vaultcore` economy (`Economy::deposit`), SQLite WAL stats &
//! fish journal, BossBar/ActionBar competitions, and interactive minigame feedback.

pub mod competition;
pub mod config;
pub mod gui;
pub mod minigame;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid;
use soulshale_plugin::abi::events::fish_state;
use soulshale_plugin::abi::worlds::weather;
use soulshale_plugin::prelude::*;
use soulshale_plugin::services::{self, Economy, ServicePriority};
use soulshale_plugin::{Particles, Sender, Sound};

use crate::competition::CompetitionManager;
use crate::config::{FishConfigBundle, FishItemDef, FishingEnvironment};
use crate::gui::FishGui;
use crate::minigame::{MinigameManager, MinigameSession, ReelResult};
use crate::storage::FishStorage;

/// Plugin ID matching `plugin.toml`.
pub const PLUGIN_ID: &str = "customfishing";
/// Admin permission.
pub const PERM_ADMIN: &str = "customfishing.admin";
/// Player base permission.
pub const PERM_USE: &str = "customfishing.use";

/// Active waiting session for non-vanilla fishing environments (`Lava` and `Void`).
#[derive(Clone, Debug)]
struct AltEnvCast {
    env: FishingEnvironment,
    depth: u8,
    biome: String,
    is_night: bool,
    is_rain: bool,
    is_thunder: bool,
    target_pos: Vec3,
    bite_at_ms: i64,
    bite_expires_ms: i64,
    bite_announced: bool,
}

/// Concurrent plugin state.
#[derive(Debug)]
pub struct CustomFishing {
    data_dir: PathBuf,
    cfg: Arc<RwLock<Arc<FishConfigBundle>>>,
    /// Persistent SQLite WAL journal & catch statistics.
    pub storage: Arc<FishStorage>,
    /// Live fishing competition coordinator.
    pub comps: Arc<CompetitionManager>,
    /// Interactive 54-slot Fish Journal GUI.
    pub gui: Arc<FishGui>,
    /// Interactive ActionBar timing minigame coordinator.
    pub minigame: Arc<MinigameManager>,
    /// Active Lava/Void cast sessions (`player_u128 -> AltEnvCast`).
    alt_casts: Arc<parking_lot::Mutex<std::collections::HashMap<u128, AltEnvCast>>>,
    /// Scheduled repeating task handles cancelled on disable.
    tasks: Arc<parking_lot::Mutex<Vec<scheduler::TaskId>>>,
    enabled: Arc<AtomicBool>,
}

impl CustomFishing {
    /// Cheap snapshot of loaded config bundle.
    #[must_use]
    pub fn config(&self) -> Arc<FishConfigBundle> {
        Arc::clone(&*self.cfg.read())
    }

    /// Cheap clone of internal `Arc` handles.
    #[must_use]
    pub fn clone_handle(&self) -> Self {
        Self {
            data_dir: self.data_dir.clone(),
            cfg: Arc::clone(&self.cfg),
            storage: Arc::clone(&self.storage),
            comps: Arc::clone(&self.comps),
            gui: Arc::clone(&self.gui),
            minigame: Arc::clone(&self.minigame),
            alt_casts: Arc::clone(&self.alt_casts),
            tasks: Arc::clone(&self.tasks),
            enabled: Arc::clone(&self.enabled),
        }
    }

    /// Reloads YAML definitions & translations from disk.
    pub fn reload(&self) -> Arc<FishConfigBundle> {
        let fresh = Arc::new(FishConfigBundle::load(&self.data_dir));
        *self.cfg.write() = Arc::clone(&fresh);
        fresh
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Reads the live season from `nieko` via PlaceholderHub/Soulshale placeholder service (fallback: `"spring"`).
#[must_use]
pub fn current_season_tag() -> String {
    services::resolve_placeholders(None, "%nieko_season%")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && !s.contains('%'))
        .unwrap_or_else(|| "spring".to_owned())
}

/// Computes `(weather_size_multiplier, is_rainy_bonus)` for `player`.
fn weather_bonus(player: Uuid) -> (f64, bool) {
    let Ok(info) = Player::new(player).info() else {
        return (1.0, false);
    };
    let Ok(w) = World(info.world).weather() else {
        return (1.0, false);
    };
    if w.weather == weather::THUNDER {
        (1.20, true)
    } else if w.weather == weather::RAIN {
        (1.12, true)
    } else {
        (1.0, false)
    }
}

/// Runtime fishing conditions evaluated against `FishItemDef` filters and dynamic weights.
#[derive(Clone, Debug)]
pub struct FishingContext<'a> {
    pub season: &'a str,
    pub environment: FishingEnvironment,
    pub liquid_depth: u8,
    pub is_night: bool,
    pub is_rain: bool,
    pub is_thunder: bool,
    pub biome: &'a str,
    pub caught_species: &'a std::collections::BTreeMap<String, (u64, f64)>,
}

impl<'a> FishingContext<'a> {
    /// Simple default water context (keeps backwards compatibility for `roll_fish`).
    #[must_use]
    pub fn simple(season: &'a str, empty_stats: &'a std::collections::BTreeMap<String, (u64, f64)>) -> Self {
        Self {
            season,
            environment: FishingEnvironment::Water,
            liquid_depth: 1,
            is_night: false,
            is_rain: false,
            is_thunder: false,
            biome: "",
            caught_species: empty_stats,
        }
    }
}

/// Computes dynamic selection weight for `fish` under `fctx`.
#[must_use]
pub fn effective_weight(fish: &FishItemDef, fctx: &FishingContext<'_>, deep_threshold: u8) -> f64 {
    let mut w = fish.weight.max(0.0);
    let m = &fish.weight_multipliers;
    if fctx.is_thunder {
        w *= m.thunder;
    } else if fctx.is_rain {
        w *= m.rain;
    }
    if fctx.is_night {
        w *= m.night;
    } else {
        w *= m.day;
    }
    if !fish.seasons.is_empty() && fish.seasons.iter().any(|s| s.eq_ignore_ascii_case(fctx.season)) {
        w *= m.season_match;
    }
    if fctx.liquid_depth >= deep_threshold {
        w *= m.deep_water;
    }
    w.max(0.0)
}

/// Scans downward from `origin` counting consecutive matching liquid blocks (`water` / `lava`).
fn scan_liquid_depth(ctx: &Ctx<'_>, world: soulshale_plugin::abi::WorldHandle, origin: BlockPos, target_substr: &str, max_scan: u8) -> u8 {
    let w = ctx.world(world);
    let mut depth = 0u8;
    for dy in 0..i32::from(max_scan) {
        let pos = BlockPos { x: origin.x, y: origin.y - dy, z: origin.z };
        let Ok(bs) = w.block(pos) else {
            break;
        };
        let key = bs.kind().and_then(|k| k.name()).unwrap_or_default().to_ascii_lowercase();
        let is_air = key.is_empty()
            || key == "minecraft:air"
            || key == "minecraft:cave_air"
            || key == "minecraft:void_air";
        if key.contains(target_substr) {
            depth = depth.saturating_add(1);
        } else if depth == 0 && dy < 8 && is_air {
            // Allow standing on a bridge/ledge up to 8 blocks above the liquid surface.
            continue;
        } else {
            break;
        }
    }
    depth
}

/// Probes player's surroundings to determine `(environment, depth, biome, is_night, is_rain, is_thunder)`.
fn probe_fishing_context(
    cfg: &FishConfigBundle,
    ctx: &Ctx<'_>,
    player: Uuid,
) -> (FishingEnvironment, u8, String, bool, bool, bool) {
    let p = Player::new(player);
    let Ok(info) = p.info() else {
        return (FishingEnvironment::Water, 1, String::new(), false, false, false);
    };
    let (mut is_rain, mut is_thunder) = (false, false);
    if let Ok(w) = World(info.world).weather() {
        if w.weather == weather::THUNDER {
            is_thunder = true;
            is_rain = true;
        } else if w.weather == weather::RAIN {
            is_rain = true;
        }
    }
    let is_night = World(info.world)
        .time()
        .map(|t| {
            let tod = t.rem_euclid(24_000);
            (13_000..23_000).contains(&tod)
        })
        .unwrap_or(false);

    let Ok(pos_info) = p.position() else {
        return (FishingEnvironment::Water, 1, String::new(), is_night, is_rain, is_thunder);
    };
    let feet = BlockPos {
        x: pos_info.pos.x.floor() as i32,
        y: pos_info.pos.y.floor() as i32,
        z: pos_info.pos.z.floor() as i32,
    };
    let biome = ctx
        .world(info.world)
        .biome(feet)
        .and_then(|k| k.name())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Sample a short ray in front of the player to estimate bobber location without raw entity hooks.
    let yaw_rad = (pos_info.yaw as f64).to_radians();
    let probe = BlockPos {
        x: (pos_info.pos.x - yaw_rad.sin() * 4.0).floor() as i32,
        y: pos_info.pos.y.floor() as i32,
        z: (pos_info.pos.z + yaw_rad.cos() * 4.0).floor() as i32,
    };
    let max_scan = cfg.env_config.max_depth_scan;

    if cfg.env_config.lava_enabled {
        let lava_d = scan_liquid_depth(ctx, info.world, probe, "lava", max_scan);
        if lava_d > 0 {
            return (FishingEnvironment::Lava, lava_d, biome, is_night, is_rain, is_thunder);
        }
    }
    let water_d = scan_liquid_depth(ctx, info.world, probe, "water", max_scan);
    if water_d > 0 {
        return (FishingEnvironment::Water, water_d, biome, is_night, is_rain, is_thunder);
    }
    // Void fishing check (inspired by `Xiao-MoMi/Custom-Fishing`'s `VoidFishingMechanic`):
    // check air column down to world floor in End/low void areas.
    if cfg.env_config.void_enabled {
        let min_y = if biome.contains("end") || biome.contains("void") { 0 } else { -64 };
        let drop_from_player = pos_info.pos.y - f64::from(min_y);
        if probe.y <= min_y + cfg.env_config.void_max_above_bottom
            && drop_from_player >= cfg.env_config.void_min_height_diff
        {
            let mut all_air = true;
            let w = ctx.world(info.world);
            for y in min_y..=probe.y {
                if let Ok(bs) = w.block(BlockPos { x: probe.x, y, z: probe.z }) {
                    let name = bs.kind().and_then(|k| k.name()).unwrap_or_default();
                    if name != "minecraft:air" && name != "minecraft:void_air" && name != "minecraft:cave_air" {
                        all_air = false;
                        break;
                    }
                }
            }
            if all_air {
                let drop = (probe.y - min_y).max(1) as u8;
                return (FishingEnvironment::Void, drop, biome, is_night, is_rain, is_thunder);
            }
        }
    }
    (FishingEnvironment::Water, 1, biome, is_night, is_rain, is_thunder)
}

/// Awards a caught fish, applies weather/minigame/first-loot bonuses, updates journal & competition.
#[allow(clippy::too_many_arguments)]
fn award_catch(
    plugin: &CustomFishing,
    ctx: &Ctx<'_>,
    player: Uuid,
    fish: &FishItemDef,
    size_cm: f64,
    season: &str,
    rainy_bonus: bool,
    weather_mult: f64,
    perfect_bonus: bool,
    env: FishingEnvironment,
    liquid_depth: u8,
) {
    let is_first = plugin.storage.catch_count(player, &fish.id) == 0;
    let first_mult = if is_first { 1.0 + fish.first_loot_bonus } else { 1.0 };
    let mult = if perfect_bonus { 1.15 } else { 1.0 };
    let final_size = ((size_cm * mult) * 10.0).round() / 10.0;
    let price = ((fish.price_for_size(final_size) * mult * first_mult) * 100.0).round() / 100.0;
    let cfg = plugin.config();
    if let Ok(stack) = build_fish_stack_with_price(fish, final_size, season, price) {
        let _ = ctx.player(player).give(&stack);
    }
    let is_record = plugin.storage.record_catch(player, &fish.id, final_size);
    let pname = Player::new(player)
        .name()
        .unwrap_or_else(|_| "Player".to_owned());
    plugin.comps.record_catch(player, &pname, final_size, price);

    let p = Player::new(player);
    if perfect_bonus {
        let _ = p.send(Text::legacy(&cfg.tr("catch.minigame_perfect", &[])));
    }
    if rainy_bonus {
        let pct = (((weather_mult - 1.0) * 100.0).round() as i32).to_string();
        let _ = p.send(Text::legacy(&cfg.tr("catch.weather_bonus", &[("pct", &pct)])));
    }
    match env {
        FishingEnvironment::Lava => {
            let _ = p.send(Text::legacy(&cfg.tr("catch.env_lava", &[("depth", &liquid_depth.to_string())])));
        }
        FishingEnvironment::Void => {
            let _ = p.send(Text::legacy(&cfg.tr("catch.env_void", &[("depth", &liquid_depth.to_string())])));
        }
        FishingEnvironment::Water if liquid_depth >= cfg.env_config.deep_water_threshold => {
            let _ = p.send(Text::legacy(&cfg.tr("catch.env_depth", &[("depth", &liquid_depth.to_string())])));
        }
        FishingEnvironment::Water => {}
    }
    if is_first && fish.first_loot_bonus > 0.0 {
        let bpct = ((fish.first_loot_bonus * 100.0).round() as i32).to_string();
        let _ = p.send(Text::legacy(&cfg.tr("catch.first_loot", &[("name", &fish.display_name), ("bonus", &bpct)])));
    }
    let _ = p.send(Text::legacy(&cfg.tr(
        "catch.caught",
        &[
            ("name", &fish.display_name),
            ("size", &format!("{final_size:.1}")),
            ("price", &format!("{price:.2}")),
            ("season", season),
        ],
    )));
    if is_record {
        let _ = p.send(Text::legacy(&cfg.tr(
            "catch.new_record",
            &[("name", &fish.display_name), ("size", &format!("{final_size:.1}"))],
        )));
    }
    if let Ok(pos) = p.position() {
        let pitch = if perfect_bonus { 1.7 } else { 1.4 };
        let _ = p.play_sound(&Sound::new("minecraft:entity.player.levelup").pitch(pitch).volume(0.6), pos.pos);
        let particle_id = match env {
            FishingEnvironment::Lava => "minecraft:flame",
            FishingEnvironment::Void => "minecraft:end_rod",
            FishingEnvironment::Water => "minecraft:splash",
        };
        let _ = p.show_particles(
            &Particles::new(particle_id).count(14).spread(Vec3 { x: 0.4, y: 0.4, z: 0.4 }),
            pos.pos,
        );
    }
}

/// Selects a contextual fish loot supporting `environments`, `liquid-depth`, `time-window`,
/// `biomes`, `loot-order` priority, and dynamic binary-search cumulative weights
/// (patterned after `Xiao-MoMi/Custom-Fishing`'s `WeightUtils`).
#[must_use]
pub fn roll_fish_with_ctx<'a>(
    cfg: &'a FishConfigBundle,
    fctx: &FishingContext<'_>,
    seed: u64,
) -> Option<&'a FishItemDef> {
    let eligible: Vec<&FishItemDef> = cfg
        .items
        .values()
        .filter(|i| i.show_in_journal)
        .filter(|i| i.environments.contains(&fctx.environment))
        .filter(|i| i.seasons.is_empty() || i.seasons.iter().any(|s| s.eq_ignore_ascii_case(fctx.season)))
        .filter(|i| i.min_depth.is_none_or(|d| fctx.liquid_depth >= d))
        .filter(|i| i.max_depth.is_none_or(|d| fctx.liquid_depth <= d))
        .filter(|i| match i.time_window.as_deref() {
            Some("day") => !fctx.is_night,
            Some("night") => fctx.is_night,
            _ => true,
        })
        .filter(|i| {
            i.biomes.is_empty()
                || (!fctx.biome.is_empty()
                    && i.biomes.iter().any(|b| fctx.biome.contains(b.as_str())))
        })
        .collect();
    if eligible.is_empty() {
        return None;
    }

    // Deterministic `loot-order`: lowest unmet order rolls before general pool.
    if let Some(ordered) = eligible
        .iter()
        .filter_map(|f| {
            let ord = f.loot_order?;
            let caught = fctx.caught_species.get(&f.id).map_or(0, |(c, _)| *c);
            (caught == 0).then_some((ord, *f))
        })
        .min_by_key(|(ord, _)| *ord)
        .map(|(_, f)| f)
    {
        return Some(ordered);
    }

    // Dynamic weighted cumulative distribution with binary search (O(log N)).
    let mut cdf: Vec<(f64, &FishItemDef)> = Vec::with_capacity(eligible.len());
    let mut total_w = 0.0;
    for fish in eligible {
        let w = effective_weight(fish, fctx, cfg.env_config.deep_water_threshold);
        if w > 0.0 {
            total_w += w;
            cdf.push((total_w, fish));
        }
    }
    if cdf.is_empty() || total_w <= 0.0 {
        return None;
    }
    let rng = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let target = (((rng >> 11) as f64) / ((1u64 << 53) as f64)) * total_w;
    let idx = cdf.partition_point(|(cum, _)| *cum < target);
    Some(cdf[idx.min(cdf.len() - 1)].1)
}

/// Selects a weighted fish loot matching `season` (year-round entries always eligible).
#[must_use]
pub fn roll_fish<'a>(cfg: &'a FishConfigBundle, season: &str, seed: u64) -> Option<&'a FishItemDef> {
    let empty = std::collections::BTreeMap::new();
    let fctx = FishingContext::simple(season, &empty);
    roll_fish_with_ctx(cfg, &fctx, seed)
}

/// Formats the hidden `[CF:id|price|size]` tag written to caught fish lore.
#[must_use]
pub fn format_fish_tag(id: &str, price: f64, size_cm: f64) -> String {
    format!("§8[CF:{id}|{price:.2}|{size_cm:.1}]")
}

/// Builds a custom fish `ItemStack` tagged with protected `minecraft:custom_data`
/// (`cf_id`, `cf_size`, `cf_mult`) AND human-readable lore.
pub fn build_fish_stack_with_price(
    fish: &FishItemDef,
    size_cm: f64,
    season: &str,
    price: f64,
) -> Result<ItemStack> {
    let safe_size = if size_cm.is_finite() && size_cm >= 0.0 {
        size_cm
    } else {
        fish.min_size.max(0.1)
    };
    let base_price = fish.price_for_size(safe_size);
    let mult = if base_price > 0.0 && price.is_finite() && price >= 0.0 {
        (price / base_price).clamp(0.0, 2.0)
    } else {
        1.0
    };
    let auth_price = ((base_price * mult) * 100.0).round() / 100.0;

    let stack = ItemStack::of(&fish.material, 1)?;
    let mut lore: Vec<Text> = fish.lore.iter().map(|l| Text::legacy(l)).collect();
    lore.push(Text::legacy(&format!(
        "§7Size: §e{safe_size:.1}cm §8| §7Season: §a{season}"
    )));
    lore.push(Text::legacy(&format!("§7Sell Value: §6${auth_price:.2}")));
    lore.push(Text::legacy(&format_fish_tag(&fish.id, auth_price, safe_size)));
    let meta = ItemMeta::new()
        .name(Text::legacy(&fish.display_name))
        .lore(lore);
    stack.apply(&meta)?;
    if let Some(ref model) = fish.item_model {
        let escaped = model.replace('"', "\\\"");
        let _ = soulshale_plugin::raw::items::set_component(
            stack.handle(),
            "minecraft:item_model",
            &format!("\"{escaped}\""),
        );
    }
    let escaped_id = fish.id.replace('\\', "\\\\").replace('"', "\\\"");
    let custom_data = if let Some(ref nid) = fish.nieko_id {
        let escaped_nid = nid.replace('\\', "\\\\").replace('"', "\\\"");
        format!(
            "{{cf_id:\"{escaped_id}\",cf_size:{safe_size:.2}d,cf_mult:{mult:.4}d,nieko_id:\"{escaped_nid}\"}}"
        )
    } else {
        format!("{{cf_id:\"{escaped_id}\",cf_size:{safe_size:.2}d,cf_mult:{mult:.4}d}}")
    };
    let _ = soulshale_plugin::raw::items::set_component(
        stack.handle(),
        "minecraft:custom_data",
        &custom_data,
    );
    Ok(stack)
}

/// Builds a custom fish `ItemStack` tagged with `customfishing:id` & base size-scaled price.
pub fn build_fish_stack(fish: &FishItemDef, size_cm: f64, season: &str) -> Result<ItemStack> {
    build_fish_stack_with_price(fish, size_cm, season, fish.price_for_size(size_cm))
}

/// Builds a custom rod or bait `ItemStack` carrying `minecraft:item_model` and `custom_data`.
pub fn build_gear_stack(gear: &crate::config::GearModifierDef, is_rod: bool) -> Result<ItemStack> {
    let stack = ItemStack::of(&gear.material, 1)?;
    let meta = ItemMeta::new()
        .name(Text::legacy(&gear.display_name))
        .lore(gear.lore.iter().map(|l| Text::legacy(l)));
    stack.apply(&meta)?;
    if let Some(ref model) = gear.item_model {
        let escaped = model.replace('"', "\\\"");
        let _ = soulshale_plugin::raw::items::set_component(
            stack.handle(),
            "minecraft:item_model",
            &format!("\"{escaped}\""),
        );
    }
    if let Some(cmd) = gear.custom_model_data {
        let _ = soulshale_plugin::raw::items::set_component(
            stack.handle(),
            "minecraft:custom_model_data",
            &format!("{{floats:[{cmd}.0f]}}"),
        );
    }
    let tag_key = if is_rod { "cf_rod" } else { "cf_bait" };
    let escaped_id = gear.id.replace('\\', "\\\\").replace('"', "\\\"");
    let _ = soulshale_plugin::raw::items::set_component(
        stack.handle(),
        "minecraft:custom_data",
        &format!("{{{tag_key}:\"{escaped_id}\"}}"),
    );
    Ok(stack)
}

/// Parses `(id, price, size_cm)` from raw SNBT or lore text containing `[CF:...]`.
/// Validates finite non-negative numbers.
#[must_use]
pub fn parse_fish_tag_str(text: &str) -> Option<(String, f64, f64)> {
    let start = text.find("[CF:")?;
    let rest = &text[start + 4..];
    let end = rest.find(']')?;
    let parts: Vec<&str> = rest[..end].split('|').collect();
    if parts.len() != 3 {
        return None;
    }
    let id = parts[0].trim().to_owned();
    let price = parts[1].parse::<f64>().ok()?;
    let size = parts[2].parse::<f64>().ok()?;
    if id.is_empty() || !price.is_finite() || price < 0.0 || !size.is_finite() || size < 0.0 {
        return None;
    }
    Some((id, price, size))
}

/// Extracts authoritative `(id, size_cm, bonus_mult)` from protected `minecraft:custom_data` SNBT.
#[must_use]
pub fn parse_fish_custom_data_str(snbt: &str) -> Option<(String, f64, f64)> {
    let id_start = snbt.find("cf_id:\"")?;
    let id_rest = &snbt[id_start + 7..];
    let id_end = id_rest.find('"')?;
    let id = id_rest[..id_end].to_owned();
    let size_start = snbt.find("cf_size:")?;
    let size_rest = &snbt[size_start + 8..];
    let size_end = size_rest
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
        .unwrap_or(size_rest.len());
    let size = size_rest[..size_end].parse::<f64>().ok()?;
    let mult = if let Some(ms) = snbt.find("cf_mult:") {
        let mr = &snbt[ms + 8..];
        let me = mr
            .find(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
            .unwrap_or(mr.len());
        mr[..me].parse::<f64>().ok().unwrap_or(1.0)
    } else {
        1.0
    };
    if id.is_empty() || !size.is_finite() || size < 0.0 || !mult.is_finite() || mult < 0.0 {
        return None;
    }
    Some((id, size, mult.clamp(0.0, 2.0)))
}

/// Computes the authoritative server-side sell price for a fish from `cfg.items` (never trusting
/// forged lore prices!). Returns `None` if `id` is unknown or computed price is invalid.
#[must_use]
pub fn authoritative_fish_price(
    cfg: &FishConfigBundle,
    id: &str,
    size_cm: f64,
    bonus_mult: f64,
) -> Option<f64> {
    let def = cfg.items.get(id)?;
    if !size_cm.is_finite() || size_cm < 0.0 || !bonus_mult.is_finite() || bonus_mult < 0.0 {
        return None;
    }
    let clamped_size = size_cm.clamp(0.0, def.max_size.max(def.min_size) * 1.5);
    let clamped_mult = bonus_mult.clamp(0.0, 2.0);
    let price = ((def.price_for_size(clamped_size) * clamped_mult) * 100.0).round() / 100.0;
    if price.is_finite() && price > 0.0 {
        Some(price)
    } else {
        None
    }
}

/// Extracts authoritative `(id, price, size_cm)` from a caught fish stack.
/// Strictly requires protected `minecraft:custom_data` AND recomputes price from `cfg.items` so
/// anvil/lore-forged `[CF:id|999999|1]` tags cannot exploit the economy.
#[must_use]
pub fn parse_fish_tag(stack: &ItemStack, cfg: &FishConfigBundle) -> Option<(String, f64, f64)> {
    let cd = stack.component("minecraft:custom_data").ok()?;
    let (id, size, mult) = parse_fish_custom_data_str(&cd)?;
    let price = authoritative_fish_price(cfg, &id, size, mult)?;
    Some((id, price, size))
}

impl ConcurrentPlugin for CustomFishing {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/customfishing"));
        let cfg = Arc::new(RwLock::new(Arc::new(FishConfigBundle::load(&data_dir))));
        let storage = match FishStorage::open(&data_dir) {
            Ok(st) => Arc::new(st),
            Err(err) => {
                soulshale_plugin::warn!(
                    "{PLUGIN_ID}: failed to open SQLite database ({err}); trying in-memory fallback"
                );
                let mem = FishStorage::in_memory().map_err(|e| {
                    soulshale_plugin::Error::msg(format!(
                        "{PLUGIN_ID}: SQLite initialization failed: {e}"
                    ))
                })?;
                Arc::new(mem)
            }
        };
        let comps = Arc::new(CompetitionManager::default());
        let gui = Arc::new(FishGui::default());
        let minigame = Arc::new(MinigameManager::default());
        let alt_casts = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let tasks = Arc::new(parking_lot::Mutex::new(Vec::new()));

        load.permission(PERM_ADMIN, PermissionDefault::Op)?;
        load.permission(PERM_USE, PermissionDefault::True)?;

        // Register `%customfishing_*%` placeholders
        let ph_storage = Arc::clone(&storage);
        let ph_cfg = Arc::clone(&cfg);
        let _ = services::register_placeholders(
            "customfishing",
            ServicePriority::Normal,
            move |player, params| {
                let c = ph_cfg.read();
                match params {
                    "species_total" => Some(c.items.len().to_string()),
                    "rods_total" => Some(c.rods.len().to_string()),
                    "baits_total" => Some(c.baits.len().to_string()),
                    "season" => Some(current_season_tag()),
                    "caught_total" => Some(
                        player
                            .map(|u| ph_storage.stats(u).total_caught)
                            .unwrap_or(0)
                            .to_string(),
                    ),
                    "max_size" => Some(format!(
                        "{:.1}",
                        player.map(|u| ph_storage.stats(u).max_size).unwrap_or(0.0)
                    )),
                    _ => None,
                }
            },
        );

        // Register commands `/cfish` and `/customfishing` (`/fishing` belongs to `rpgskills`).
        for alias in ["customfishing", "cfish"] {
            load.command(build_command(alias))?;
        }

        // Intercept caught fish -> launch interactive minigame OR award seasonal fish directly!
        load.on::<event::PlayerFish>().handle(|plugin, ctx, ev| {
            let player = ev.player();
            if plugin.minigame.has_active(player) {
                ev.cancel();
                if let Some((sess, res)) = plugin.minigame.reel(player) {
                    match res {
                        ReelResult::Perfect => {
                            let (env, depth, _, _, _, _) = probe_fishing_context(&plugin.config(), ctx, player);
                            award_catch(
                                plugin,
                                ctx,
                                player,
                                &sess.fish,
                                sess.base_size_cm,
                                &sess.season,
                                sess.rainy_bonus,
                                sess.weather_mult,
                                true,
                                env,
                                depth,
                            );
                        }
                        ReelResult::Good => {
                            let _ = Player::new(player)
                                .send(Text::legacy(&plugin.config().tr("catch.minigame_good", &[])));
                            let (env, depth, _, _, _, _) = probe_fishing_context(&plugin.config(), ctx, player);
                            award_catch(
                                plugin,
                                ctx,
                                player,
                                &sess.fish,
                                sess.base_size_cm,
                                &sess.season,
                                sess.rainy_bonus,
                                sess.weather_mult,
                                false,
                                env,
                                depth,
                            );
                        }
                        ReelResult::Miss => {
                            let _ = Player::new(player).send(Text::legacy(
                                &plugin.config().tr("catch.minigame_escaped", &[]),
                            ));
                        }
                    }
                }
                return Ok(());
            }

            // Handle non-vanilla Lava/Void casts & reel-ins (`Xiao-MoMi/Custom-Fishing` parity).
            let state = ev.state();
            let pkey = (u128::from(player.hi) << 64) | u128::from(player.lo);
            if state == fish_state::FISHING {
                let cfg = plugin.config();
                let (env, depth, biome, is_night, is_rain, is_thunder) =
                    probe_fishing_context(&cfg, ctx, player);
                if matches!(env, FishingEnvironment::Lava | FishingEnvironment::Void) {
                    let seed = (now_ms() as u64) ^ player.hi ^ player.lo;
                    let wait_ms = 2_500 + ((seed % 3_000) as i64);
                    let now = now_ms();
                    let target_pos = Player::new(player)
                        .position()
                        .map(|pi| {
                            let rad = (pi.yaw as f64).to_radians();
                            Vec3 {
                                x: pi.pos.x - rad.sin() * 4.0,
                                y: pi.pos.y,
                                z: pi.pos.z + rad.cos() * 4.0,
                            }
                        })
                        .unwrap_or(Vec3 { x: 0.0, y: 0.0, z: 0.0 });
                    plugin.alt_casts.lock().insert(
                        pkey,
                        AltEnvCast {
                            env,
                            depth,
                            biome,
                            is_night,
                            is_rain,
                            is_thunder,
                            target_pos,
                            bite_at_ms: now + wait_ms,
                            bite_expires_ms: now + wait_ms + 3_500,
                            bite_announced: false,
                        },
                    );
                    let msg_key = if env == FishingEnvironment::Lava {
                        "catch.alt_cast_lava"
                    } else {
                        "catch.alt_cast_void"
                    };
                    let _ = Player::new(player).action_bar(Text::legacy(&cfg.tr(msg_key, &[])));
                } else {
                    plugin.alt_casts.lock().remove(&pkey);
                }
                return Ok(());
            }

            if (state == fish_state::REEL_IN || state == fish_state::IN_GROUND)
                && let Some(cast) = plugin.alt_casts.lock().remove(&pkey)
            {
                let now = now_ms();
                if now >= cast.bite_at_ms && now <= cast.bite_expires_ms {
                    let cfg = plugin.config();
                    let season = current_season_tag();
                    let pstats = plugin.storage.stats(player);
                    let fctx = FishingContext {
                        season: &season,
                        environment: cast.env,
                        liquid_depth: cast.depth,
                        is_night: cast.is_night,
                        is_rain: cast.is_rain,
                        is_thunder: cast.is_thunder,
                        biome: &cast.biome,
                        caught_species: &pstats.by_species,
                    };
                    let seed = (now as u64) ^ player.hi ^ player.lo;
                    if let Some(fish) = roll_fish_with_ctx(&cfg, &fctx, seed) {
                        let (weather_mult, rainy_bonus) = weather_bonus(player);
                        let span = (fish.max_size - fish.min_size).max(0.0);
                        let frac = (((seed.rotate_left(13)) >> 11) as f64) / ((1u64 << 53) as f64);
                        let size_cm = (((fish.min_size + frac * span) * weather_mult) * 10.0).round() / 10.0;
                        if cfg.minigame_enabled
                            && fish.minigame_enabled
                            && plugin.minigame.is_enabled_for(player)
                        {
                            let sess = MinigameSession::new(
                                fish.clone(),
                                size_cm,
                                season,
                                weather_mult,
                                rainy_bonus,
                                8_000,
                                now,
                                seed,
                                2,
                            );
                            let _ = Player::new(player)
                                .send(Text::legacy(&cfg.tr("catch.minigame_start", &[])));
                            plugin.minigame.start(player, sess);
                        } else {
                            award_catch(
                                plugin,
                                ctx,
                                player,
                                fish,
                                size_cm,
                                &season,
                                rainy_bonus,
                                weather_mult,
                                false,
                                cast.env,
                                cast.depth,
                            );
                        }
                    }
                }
                return Ok(());
            }

            if state != fish_state::CAUGHT_FISH {
                return Ok(());
            }
            let cfg = plugin.config();
            let season = current_season_tag();
            let (env, liquid_depth, biome, is_night, is_rain, is_thunder) =
                probe_fishing_context(&cfg, ctx, player);
            let pstats = plugin.storage.stats(player);
            let fctx = FishingContext {
                season: &season,
                environment: env,
                liquid_depth,
                is_night,
                is_rain,
                is_thunder,
                biome: &biome,
                caught_species: &pstats.by_species,
            };
            let seed = (now_ms() as u64) ^ player.hi ^ player.lo;
            let Some(fish) = roll_fish_with_ctx(&cfg, &fctx, seed) else {
                return Ok(());
            };
            ev.cancel();
            let (weather_mult, rainy_bonus) = weather_bonus(player);
            let span = (fish.max_size - fish.min_size).max(0.0);
            let frac = (((seed.rotate_left(13)) >> 11) as f64) / ((1u64 << 53) as f64);
            let size_cm = (((fish.min_size + frac * span) * weather_mult) * 10.0).round() / 10.0;

            if cfg.minigame_enabled
                && fish.minigame_enabled
                && plugin.minigame.is_enabled_for(player)
            {
                let sess = MinigameSession::new(
                    fish.clone(),
                    size_cm,
                    season,
                    weather_mult,
                    rainy_bonus,
                    8_000,
                    now_ms(),
                    seed,
                    2,
                );
                let _ = Player::new(player)
                    .send(Text::legacy(&cfg.tr("catch.minigame_start", &[])));
                plugin.minigame.start(player, sess);
            } else {
                award_catch(
                    plugin,
                    ctx,
                    player,
                    fish,
                    size_cm,
                    &season,
                    rainy_bonus,
                    weather_mult,
                    false,
                    env,
                    liquid_depth,
                );
            }
            Ok(())
        })?;

        load.on::<event::InventoryClick>().handle(|plugin, ctx, ev| {
            plugin.gui.on_click(plugin, ctx, ev);
            Ok(())
        })?;
        load.on::<event::InventoryClose>()
            .skip_own()
            .handle(|plugin, _ctx, ev| {
                plugin.gui.on_close(ev);
                Ok(())
            })?;
        load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
            let pkey = (u128::from(ev.player().hi) << 64) | u128::from(ev.player().lo);
            plugin.alt_casts.lock().remove(&pkey);
            plugin.gui.clear_player(ev.player());
            plugin.minigame.clear_player(ev.player());
            Ok(())
        })?;
        load.on::<event::PlayerDeath>().handle(|plugin, _ctx, ev| {
            let pkey = (u128::from(ev.player().hi) << 64) | u128::from(ev.player().lo);
            plugin.alt_casts.lock().remove(&pkey);
            Ok(())
        })?;
        load.on::<event::PlayerChangeWorld>().handle(|plugin, _ctx, ev| {
            let pkey = (u128::from(ev.player().hi) << 64) | u128::from(ev.player().lo);
            plugin.alt_casts.lock().remove(&pkey);
            Ok(())
        })?;

        Ok(Self {
            data_dir,
            cfg,
            storage,
            comps,
            gui,
            minigame,
            alt_casts,
            tasks,
            enabled: Arc::new(AtomicBool::new(false)),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta(PERM_ADMIN, "Quản trị CustomFishing", "Manage CustomFishing", "/cfish", 2);
        abi_support::perms::register_perm_meta(PERM_USE, "Sử dụng CustomFishing", "Use CustomFishing", "/cfish", 0);
        self.enabled.store(true, Ordering::Release);

        // Fast interactive minigame ActionBar ticker (every 4 ticks = 0.2s)
        let mg_handle = self.clone_handle();
        let mg_running = Arc::clone(&self.enabled);
        if let Ok(tid) = scheduler::every(Owner::Global, 4, 4, move |_ctx| {
            if !mg_running.load(Ordering::Acquire) {
                return Ok(());
            }
            let now = now_ms();
            let (updates, expired) = mg_handle.minigame.tick_all(now);
            if !updates.is_empty() || !expired.is_empty() {
                let cfg = mg_handle.config();
                for (u, bar) in updates {
                    let msg = cfg.tr(
                        "catch.minigame_bar",
                        &[("bar", &bar), ("seconds", "...")],
                    );
                    let _ = Player::new(u).action_bar(Text::legacy(&msg));
                }
                for u in expired {
                    let _ = Player::new(u).send(Text::legacy(&cfg.tr("catch.minigame_escaped", &[])));
                }
            }
            // Drive active Lava/Void waiting & bite cues
            let mut alt_guard = mg_handle.alt_casts.lock();
            if !alt_guard.is_empty() {
                let cfg = mg_handle.config();
                let mut expired_keys = Vec::new();
                for (&key, cast) in alt_guard.iter_mut() {
                    let u = Uuid {
                        hi: (key >> 64) as u64,
                        lo: key as u64,
                    };
                    if now > cast.bite_expires_ms {
                        expired_keys.push(key);
                        continue;
                    }
                    let p = Player::new(u);
                    let particle = if cast.env == FishingEnvironment::Lava {
                        "minecraft:flame"
                    } else {
                        "minecraft:end_rod"
                    };
                    if now >= cast.bite_at_ms {
                        if !cast.bite_announced {
                            cast.bite_announced = true;
                            let _ = p.action_bar(Text::legacy(&cfg.tr("catch.alt_bite", &[])));
                            let _ = p.play_sound(
                                &Sound::new("minecraft:entity.fishing_bobber.splash")
                                    .volume(0.8)
                                    .pitch(if cast.env == FishingEnvironment::Lava { 0.8 } else { 1.4 }),
                                cast.target_pos,
                            );
                        }
                        let _ = p.show_particles(
                            &Particles::new(particle)
                                .count(6)
                                .spread(Vec3 { x: 0.35, y: 0.35, z: 0.35 }),
                            cast.target_pos,
                        );
                    } else {
                        let _ = p.show_particles(
                            &Particles::new(particle)
                                .count(1)
                                .spread(Vec3 { x: 0.25, y: 0.1, z: 0.25 }),
                            cast.target_pos,
                        );
                    }
                }
                for k in expired_keys {
                    alt_guard.remove(&k);
                }
            }
            drop(alt_guard);
            Ok(())
        }) {
            self.tasks.lock().push(tid);
        }

        // Competition expiration & live actionbar update loop
        let p_handle = self.clone_handle();
        let running = Arc::clone(&self.enabled);
        if let Ok(tid) = scheduler::every(Owner::Global, 40, 40, move |_ctx| {
            if !running.load(Ordering::Acquire) {
                return Ok(());
            }
            let now = now_ms();
            if let Some(finished) = p_handle.comps.finish_if_expired(now) {
                let cfg = p_handle.config();
                let (winner, score) = finished.leader();
                let msg = if finished.scores.is_empty() {
                    cfg.tr("comp.no_winner", &[])
                } else {
                    cfg.tr("comp.ended", &[("winner", &winner), ("score", &format!("{score:.1}"))])
                };
                for p in Player::online().unwrap_or_default() {
                    let _ = p.send(Text::legacy(&msg));
                }
                if let Some((w_uuid, w_name, _)) = finished.leader_entry()
                    && cfg.comp_reward_money > 0.0
                    && matches!(Economy::deposit(w_uuid, "", cfg.comp_reward_money), Ok(out) if out.is_done())
                {
                    let rmsg = cfg.tr(
                        "comp.reward_paid",
                        &[
                            ("amount", &format!("{:.0}", cfg.comp_reward_money)),
                            ("winner", &w_name),
                        ],
                    );
                    for p in Player::online().unwrap_or_default() {
                        let _ = p.send(Text::legacy(&rmsg));
                    }
                }
            } else if let Some(active) = p_handle.comps.snapshot() {
                let cfg = p_handle.config();
                let left = ((active.end_ms - now).max(0) / 1000).to_string();
                let (leader, score) = active.leader();
                let bar = cfg.tr(
                    "comp.bossbar",
                    &[
                        ("goal", &active.goal),
                        ("seconds", &left),
                        ("leader", &leader),
                        ("score", &format!("{score:.1}")),
                    ],
                );
                for p in Player::online().unwrap_or_default() {
                    if !p_handle.minigame.has_active(p.uuid()) {
                        let _ = p.action_bar(Text::legacy(&bar));
                    }
                }
            }
            Ok(())
        }) {
            self.tasks.lock().push(tid);
        }

        let c = self.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, fish_items={}, rods={}, baits={}, competitions={}, season={})",
            env!("CARGO_PKG_VERSION"),
            c.root_dir.display(),
            c.items.len(),
            c.rods.len(),
            c.baits.len(),
            c.competitions.len(),
            current_season_tag(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.enabled.store(false, Ordering::Release);
        for task in self.tasks.lock().drain(..) {
            let _ = task.cancel();
        }
        self.alt_casts.lock().clear();
        self.minigame.clear_all();
        self.gui.clear_all();
        Ok(())
    }
}

fn build_command(name: &str) -> Command<CustomFishing, soulshale_plugin::Concurrent> {
    type Cmd = Command<CustomFishing, soulshale_plugin::Concurrent>;
    Cmd::literal(name)
        .executes(|plugin, _ctx, inv| {
            inv.reply(&Text::legacy(&plugin.config().tr("general.help", &[])))?;
            Ok(1)
        })
        .then(Cmd::literal("help").executes(|plugin, _ctx, inv| {
            inv.reply(&Text::legacy(&plugin.config().tr("general.help", &[])))?;
            Ok(1)
        }))
        .then(Cmd::literal("status").executes(|plugin, _ctx, inv| {
            let c = plugin.config();
            inv.reply(&Text::legacy(&format!(
                "§b[CustomFishing] §fv{} | fish={} | rods={} | baits={} | comps={} | season={} | lang={}",
                env!("CARGO_PKG_VERSION"),
                c.items.len(),
                c.rods.len(),
                c.baits.len(),
                c.competitions.len(),
                current_season_tag(),
                c.language
            )))?;
            Ok(1)
        }))
        .then(Cmd::literal("minigame").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let on = plugin.minigame.toggle_player(u);
            let key = if on {
                "catch.minigame_on"
            } else {
                "catch.minigame_off"
            };
            inv.reply(&Text::legacy(&plugin.config().tr(key, &[])))?;
            Ok(1)
        }))
        .then(
            Cmd::literal("reload")
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| {
                    let c = plugin.reload();
                    inv.reply(&Text::legacy(&c.tr(
                        "general.reloaded",
                        &[
                            ("items", &c.items.len().to_string()),
                            ("rods", &c.rods.len().to_string()),
                            ("baits", &c.baits.len().to_string()),
                            ("comps", &c.competitions.len().to_string()),
                        ],
                    )))?;
                    Ok(1)
                }),
        )
        .then(Cmd::literal("stats").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let c = plugin.config();
            let s = plugin.storage.stats(u);
            inv.reply(&Text::legacy(&c.tr(
                "stats.summary",
                &[
                    ("total", &s.total_caught.to_string()),
                    ("species", &s.unique_species.to_string()),
                    ("max_species", &c.items.values().filter(|i| i.show_in_journal).count().to_string()),
                    ("max_size", &format!("{:.1}", s.max_size)),
                    ("season", &current_season_tag()),
                ],
            )))?;
            Ok(1)
        }))
        .then(Cmd::literal("journal").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let _ = p_handle.gui.open_journal(&p_handle, ctx, u, 0);
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("gui").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let _ = p_handle.gui.open_journal(&p_handle, ctx, u, 0);
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("sell").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let c = p_handle.config();
                let Ok(stack) = ctx.player(u).slot("weapon.mainhand") else {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                };
                let Some((id, unit_price, size)) = parse_fish_tag(&stack, &c) else {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                };
                let count = stack.count().unwrap_or(1);
                let total = unit_price * f64::from(count);
                if !total.is_finite() || total <= 0.0 {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                }
                let backup = stack.try_clone().ok();
                let empty = ItemStack::from_handle(soulshale_plugin::abi::item_stack::EMPTY);
                // Remove item FIRST and verify success before paying (prevents sell dupe).
                if ctx.player(u).set_slot("weapon.mainhand", &empty).is_err() {
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                }
                match Economy::deposit(u, "", total) {
                    Ok(out) if out.is_done() => {
                        let name = c.items.get(&id).map_or(id.as_str(), |d| d.display_name.as_str());
                        let _ = Player::new(u).send(Text::legacy(&c.tr(
                            "market.sold_one",
                            &[
                                ("name", name),
                                ("size", &format!("{size:.1}")),
                                ("price", &format!("{total:.2}")),
                            ],
                        )));
                    }
                    _ => {
                        if let Some(ref orig) = backup {
                            let _ = ctx.player(u).set_slot("weapon.mainhand", orig);
                        }
                        let _ = Player::new(u).send(Text::legacy(&c.tr("market.eco_unavailable", &[])));
                    }
                }
                Ok(())
            });
            Ok(1)
        }))
        .then(Cmd::literal("sellall").executes(|plugin, _ctx, inv| {
            let Sender::Player(u) = inv.sender() else {
                inv.reply(&Text::legacy(&plugin.config().tr("general.player_only", &[])))?;
                return Ok(0);
            };
            let p_handle = plugin.clone_handle();
            let _ = scheduler::run_on(Owner::Entity(u), 0, move |ctx| {
                let c = p_handle.config();
                let mut total = 0.0_f64;
                let mut count_fish = 0u32;
                let mut removed: Vec<(String, ItemStack)> = Vec::new();
                let empty = ItemStack::from_handle(soulshale_plugin::abi::item_stack::EMPTY);
                for idx in 0..36u32 {
                    let slot_name = format!("container.{idx}");
                    if let Ok(stack) = ctx.player(u).slot(&slot_name)
                        && !stack.is_empty()
                        && let Some((_, unit_price, _)) = parse_fish_tag(&stack, &c)
                    {
                        let n = stack.count().unwrap_or(1);
                        let line_total = unit_price * f64::from(n);
                        if !line_total.is_finite() || line_total <= 0.0 {
                            continue;
                        }
                        let backup = match stack.try_clone() {
                            Ok(b) => b,
                            Err(_) => continue,
                        };
                        // Clear slot BEFORE depositing; only tally slots that cleared cleanly.
                        if ctx.player(u).set_slot(&slot_name, &empty).is_ok() {
                            total += line_total;
                            count_fish = count_fish.saturating_add(n);
                            removed.push((slot_name, backup));
                        }
                    }
                }
                if count_fish == 0 || !total.is_finite() || total <= 0.0 {
                    for (sn, orig) in removed {
                        let _ = ctx.player(u).set_slot(&sn, &orig);
                    }
                    let _ = Player::new(u).send(Text::legacy(&c.tr("market.nothing_to_sell", &[])));
                    return Ok(());
                }
                match Economy::deposit(u, "", total) {
                    Ok(out) if out.is_done() => {
                        let _ = Player::new(u).send(Text::legacy(&c.tr(
                            "market.sold_all",
                            &[
                                ("count", &count_fish.to_string()),
                                ("total", &format!("{total:.2}")),
                            ],
                        )));
                    }
                    _ => {
                        for (sn, orig) in removed {
                            let _ = ctx.player(u).set_slot(&sn, &orig);
                        }
                        let _ = Player::new(u).send(Text::legacy(&c.tr("market.eco_unavailable", &[])));
                    }
                }
                Ok(())
            });
            Ok(1)
        }))
        .then(
            Cmd::literal("comp")
                .then(Cmd::literal("status").executes(|plugin, _ctx, inv| {
                    let c = plugin.config();
                    if let Some(a) = plugin.comps.snapshot() {
                        let left = ((a.end_ms - now_ms()).max(0) / 1000).to_string();
                        let (leader, score) = a.leader();
                        inv.reply(&Text::legacy(&c.tr(
                            "comp.status",
                            &[
                                ("goal", &a.goal),
                                ("seconds", &left),
                                ("leader", &leader),
                                ("score", &format!("{score:.1}")),
                            ],
                        )))?;
                    } else {
                        inv.reply(&Text::legacy(&c.tr("comp.none_active", &[])))?;
                    }
                    Ok(1)
                }))
                .then(
                    Cmd::literal("start")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            if plugin.comps.start("CATCH_AMOUNT", 300, now_ms()) {
                                let msg = c.tr("comp.started", &[("goal", "CATCH_AMOUNT"), ("seconds", "300")]);
                                inv.reply(&Text::legacy(&msg))?;
                                for p in Player::online().unwrap_or_default() {
                                    let _ = p.send(Text::legacy(&msg));
                                }
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.already_active", &[])))?;
                                Ok(0)
                            }
                        })
                        .then(Cmd::argument("goal", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            let raw_goal = inv.string("goal").unwrap_or("CATCH_AMOUNT").to_ascii_uppercase();
                            let goal = match raw_goal.as_str() {
                                "CATCH_AMOUNT" | "TOTAL_SCORE" | "MAX_SIZE" | "TOTAL_SIZE" => raw_goal.as_str(),
                                _ => "CATCH_AMOUNT",
                            };
                            if plugin.comps.start(goal, 300, now_ms()) {
                                let msg = c.tr("comp.started", &[("goal", goal), ("seconds", "300")]);
                                inv.reply(&Text::legacy(&msg))?;
                                for p in Player::online().unwrap_or_default() {
                                    let _ = p.send(Text::legacy(&msg));
                                }
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.already_active", &[])))?;
                                Ok(0)
                            }
                        })),
                )
                .then(
                    Cmd::literal("stop")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| {
                            let c = plugin.config();
                            if let Some(fin) = plugin.comps.stop() {
                                let (winner, score) = fin.leader();
                                let msg = if fin.scores.is_empty() {
                                    c.tr("comp.no_winner", &[])
                                } else {
                                    c.tr("comp.ended", &[("winner", &winner), ("score", &format!("{score:.1}"))])
                                };
                                inv.reply(&Text::legacy(&msg))?;
                                Ok(1)
                            } else {
                                inv.reply(&Text::legacy(&c.tr("comp.none_active", &[])))?;
                                Ok(0)
                            }
                        }),
                ),
        )
        .then(
            Cmd::literal("give")
                .requires(PERM_ADMIN)
                .then(
                    Cmd::argument("player", ArgType::Player).then(
                        Cmd::argument("id", ArgType::Word).executes(|plugin, _ctx, inv| {
                            let Some(&target) = inv.players("player").first() else {
                                return Ok(0);
                            };
                            let Some(id) = inv.string("id").map(str::to_owned) else {
                                return Ok(0);
                            };
                            let c = plugin.config();
                            if let Some(fish) = c.items.get(&id).cloned() {
                                let size = ((fish.min_size + fish.max_size) * 0.5 * 10.0).round() / 10.0;
                                let season = current_season_tag();
                                let _ = scheduler::run_on(Owner::Entity(target), 0, move |ctx| {
                                    if let Ok(stack) = build_fish_stack(&fish, size, &season) {
                                        let _ = ctx.player(target).give(&stack);
                                    }
                                    Ok(())
                                });
                                inv.reply(&Text::legacy(&format!("§a✓ Gave {id} ({size:.1}cm)")))?;
                                return Ok(1);
                            }
                            if let Some(rod) = c.rods.get(&id).cloned() {
                                let _ = scheduler::run_on(Owner::Entity(target), 0, move |ctx| {
                                    if let Ok(stack) = build_gear_stack(&rod, true) {
                                        let _ = ctx.player(target).give(&stack);
                                    }
                                    Ok(())
                                });
                                inv.reply(&Text::legacy(&format!("§a✓ Gave rod {id}")))?;
                                return Ok(1);
                            }
                            if let Some(bait) = c.baits.get(&id).cloned() {
                                let _ = scheduler::run_on(Owner::Entity(target), 0, move |ctx| {
                                    if let Ok(stack) = build_gear_stack(&bait, false) {
                                        let _ = ctx.player(target).give(&stack);
                                    }
                                    Ok(())
                                });
                                inv.reply(&Text::legacy(&format!("§a✓ Gave bait {id}")))?;
                                return Ok(1);
                            }
                            inv.reply(&Text::legacy(&format!("§cUnknown fishing id: {id}")))?;
                            Ok(0)
                        }),
                    ),
                ),
        )
}

soulshale_plugin::export_plugin!(concurrent CustomFishing);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_lab_customfishing_and_tracks_stats_and_comps() {
        let dir = std::path::Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CustomFishing");
        if dir.is_dir() {
            let cfg = FishConfigBundle::load(dir);
            assert!(cfg.items.len() >= 10, "expected >=10 fish items, got {}", cfg.items.len());
            assert!(cfg.items.contains_key("clam"));
            assert!(cfg.items.contains_key("crab"));
            assert_eq!(
                cfg.items.get("blue_jellyfish").and_then(|f| f.item_model.as_deref()),
                Some("customfishing:blue_jellyfish")
            );
            assert_eq!(
                cfg.items.get("octopus").and_then(|f| f.item_model.as_deref()),
                Some("customfishing:octopus_fish")
            );
            assert_eq!(
                cfg.rods.get("beginner_rod").and_then(|r| r.item_model.as_deref()),
                Some("customfishing:beginner_rod")
            );
            assert_eq!(
                cfg.baits.get("simple_bait").and_then(|b| b.item_model.as_deref()),
                Some("customfishing:simple_bait")
            );
            let rolled = roll_fish(&cfg, "summer", 42);
            assert!(rolled.is_some());
        }

        let st = FishStorage::in_memory().expect("db");
        let p = Uuid { hi: 1, lo: 2 };
        assert!(st.record_catch(p, "crab", 25.0));
        assert!(!st.record_catch(p, "crab", 20.0));
        assert!(st.record_catch(p, "crab", 35.5));
        let stats = st.stats(p);
        assert_eq!(stats.total_caught, 3);
        assert_eq!(stats.unique_species, 1);
        assert!((stats.max_size - 35.5).abs() < 0.01);

        let cm = CompetitionManager::default();
        assert!(cm.start("MAX_SIZE", 60, 1000));
        cm.record_catch(p, "Alice", 22.0, 50.0);
        cm.record_catch(p, "Alice", 41.2, 80.0);
        assert_eq!(cm.snapshot().expect("active").leader(), ("Alice".to_owned(), 41.2));
        assert!(cm.finish_if_expired(62_000).is_some());
    }

    #[test]
    fn en_and_vi_translations_have_exact_key_parity() {
        let dir = std::env::temp_dir().join("cfish_parity_test");
        let cfg = FishConfigBundle::load(&dir);
        let en = cfg.translations.get("en").expect("en");
        let vi = cfg.translations.get("vi").expect("vi");
        let en_keys: std::collections::BTreeSet<&String> = en.keys().collect();
        let vi_keys: std::collections::BTreeSet<&String> = vi.keys().collect();
        assert_eq!(en_keys, vi_keys, "en.yml and vi.yml keys must match 1:1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dynamic_weights_depth_lava_void_and_loot_order_work() {
        use crate::config::WeightMultipliers;
        let tmp_dir = std::env::temp_dir().join("cfish_dyn_weights_test");
        let _ = std::fs::remove_dir_all(&tmp_dir);
        let mut cfg = FishConfigBundle::load(&tmp_dir);
        cfg.items.clear();
        let mk_fish = |id: &str, envs: Vec<FishingEnvironment>, min_d: Option<u8>, order: Option<u32>, wm: WeightMultipliers| FishItemDef {
            id: id.to_owned(),
            material: "minecraft:cod".to_owned(),
            display_name: id.to_owned(),
            lore: Vec::new(),
            min_size: 10.0,
            max_size: 20.0,
            base_price: 10.0,
            size_bonus_price: 0.5,
            show_in_journal: true,
            seasons: vec!["winter".to_owned()],
            weight: 10.0,
            minigame_enabled: true,
            item_model: None,
            nieko_id: None,
            environments: envs,
            min_depth: min_d,
            max_depth: None,
            time_window: None,
            biomes: Vec::new(),
            loot_order: order,
            first_loot_bonus: 0.5,
            weight_multipliers: wm,
        };
        let wm_boost = WeightMultipliers {
            rain: 2.0,
            thunder: 3.0,
            day: 1.0,
            night: 2.5,
            season_match: 1.5,
            deep_water: 2.0,
        };
        cfg.items.insert("lava_eel".to_owned(), mk_fish("lava_eel", vec![FishingEnvironment::Lava], Some(2), None, wm_boost.clone()));
        cfg.items.insert("void_koi".to_owned(), mk_fish("void_koi", vec![FishingEnvironment::Void], None, None, WeightMultipliers::default()));
        cfg.items.insert("deep_tuna".to_owned(), mk_fish("deep_tuna", vec![FishingEnvironment::Water], Some(6), Some(1), wm_boost.clone()));
        cfg.items.insert("shallow_carp".to_owned(), mk_fish("shallow_carp", vec![FishingEnvironment::Water], None, Some(2), WeightMultipliers::default()));

        let caught = std::collections::BTreeMap::new();
        // Lava filters strictly to lava_eel when depth >= 2
        let lava_ctx = FishingContext {
            season: "winter",
            environment: FishingEnvironment::Lava,
            liquid_depth: 3,
            is_night: true,
            is_rain: false,
            is_thunder: false,
            biome: "minecraft:nether_wastes",
            caught_species: &caught,
        };
        assert_eq!(roll_fish_with_ctx(&cfg, &lava_ctx, 7).unwrap().id, "lava_eel");
        let shallow_lava = FishingContext { liquid_depth: 1, ..lava_ctx };
        assert!(roll_fish_with_ctx(&cfg, &shallow_lava, 7).is_none());

        // Void filters strictly to void_koi
        let void_ctx = FishingContext {
            season: "winter",
            environment: FishingEnvironment::Void,
            liquid_depth: 10,
            is_night: false,
            is_rain: false,
            is_thunder: false,
            biome: "minecraft:the_end",
            caught_species: &caught,
        };
        assert_eq!(roll_fish_with_ctx(&cfg, &void_ctx, 1).unwrap().id, "void_koi");

        // Loot-order picks lowest unmet eligible species first (`deep_tuna` order 1 when depth >= 6)
        let deep_ctx = FishingContext {
            season: "winter",
            environment: FishingEnvironment::Water,
            liquid_depth: 8,
            is_night: true,
            is_rain: true,
            is_thunder: true,
            biome: "minecraft:deep_ocean",
            caught_species: &caught,
        };
        assert_eq!(roll_fish_with_ctx(&cfg, &deep_ctx, 99).unwrap().id, "deep_tuna");
        // Once deep_tuna is caught, loot-order advances to shallow_carp (order 2)
        let mut caught2 = caught.clone();
        caught2.insert("deep_tuna".to_owned(), (1, 15.0));
        let deep_ctx2 = FishingContext { caught_species: &caught2, ..deep_ctx };
        assert_eq!(roll_fish_with_ctx(&cfg, &deep_ctx2, 99).unwrap().id, "shallow_carp");

        // Dynamic weight calculation: 10 * thunder(3) * night(2.5) * season(1.5) * deep(2) = 225.0
        let w = effective_weight(&cfg.items["deep_tuna"], &deep_ctx, 5);
        assert!((w - 225.0).abs() < 1e-6, "got {w}");

        // Storage catch_count / has_caught helper (zero schema migration!)
        let st = FishStorage::in_memory().expect("db");
        let u = Uuid { hi: 9, lo: 9 };
        assert_eq!(st.catch_count(u, "deep_tuna"), 0);
        assert!(!st.has_caught(u, "deep_tuna"));
        let _ = st.record_catch(u, "deep_tuna", 18.0);
        assert_eq!(st.catch_count(u, "deep_tuna"), 1);
        assert!(st.has_caught(u, "deep_tuna"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fish_tag_preserves_boosted_price_round_trip() {
        let boosted = 17.25_f64;
        let size = 24.3_f64;
        let tag = format_fish_tag("deep_tuna", boosted, size);
        let parsed = parse_fish_tag_str(&format!("lore:[\"{tag}\"]")).expect("parsed tag");
        assert_eq!(parsed.0, "deep_tuna");
        assert!((parsed.1 - boosted).abs() < 1e-6);
        assert!((parsed.2 - size).abs() < 1e-6);
        // Reject forged NaN/Inf/negative prices
        assert!(parse_fish_tag_str("[CF:deep_tuna|NaN|10.0]").is_none());
        assert!(parse_fish_tag_str("[CF:deep_tuna|inf|10.0]").is_none());
        assert!(parse_fish_tag_str("[CF:deep_tuna|-5.0|10.0]").is_none());

        // Authoritative price recomputation from cfg.items ignores forged lore prices
        let tmp_dir = std::env::temp_dir().join("cfish_auth_price_test");
        let mut cfg = FishConfigBundle::load(&tmp_dir);
        cfg.items.insert(
            "salmon_gold".to_owned(),
            FishItemDef {
                id: "salmon_gold".to_owned(),
                material: "minecraft:salmon".to_owned(),
                display_name: "Gold Salmon".to_owned(),
                lore: Vec::new(),
                min_size: 10.0,
                max_size: 20.0,
                base_price: 10.0,
                size_bonus_price: 1.0,
                show_in_journal: true,
                seasons: Vec::new(),
                weight: 10.0,
                minigame_enabled: false,
                item_model: None,
                nieko_id: None,
                environments: vec![FishingEnvironment::Water],
                min_depth: None,
                max_depth: None,
                time_window: None,
                biomes: Vec::new(),
                loot_order: None,
                first_loot_bonus: 0.0,
                weight_multipliers: crate::config::WeightMultipliers::default(),
            },
        );
        let cd = r#"{cf_id:"salmon_gold",cf_size:15.0d,cf_mult:1.15d}"#;
        let (id, sz, mult) = parse_fish_custom_data_str(cd).expect("custom data");
        assert_eq!(id, "salmon_gold");
        assert!((sz - 15.0).abs() < 1e-6);
        assert!((mult - 1.15).abs() < 1e-6);
        // base = 10 + (15-10)*1 = 15.0; * 1.15 = 17.25
        let price = authoritative_fish_price(&cfg, &id, sz, mult).expect("auth price");
        assert!((price - 17.25).abs() < 1e-6);
        // Huge forged multiplier is clamped to 2.0x; unknown fish returns None
        let clamped = authoritative_fish_price(&cfg, "salmon_gold", 15.0, 9999.0).expect("clamped");
        assert!((clamped - 30.0).abs() < 1e-6);
        assert!(authoritative_fish_price(&cfg, "forged_fish", 15.0, 1.0).is_none());
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
