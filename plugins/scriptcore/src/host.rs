//! Host API abstraction & Soulshale SDK 1.3 bridge for Rhai scripts.
//!
//! All Rhai host helper functions delegate through [`HostBridge`], enabling real Soulshale
//! execution in production and full mock/capture verification in unit tests.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use rand::Rng;
use rhai::{Dynamic, Engine, Map, Scope};
use soulshale_abi::{BlockPos, Location, Uuid, Vec3};
use soulshale_plugin::services::Economy;
use soulshale_plugin::{
    Ctx, DataHolder, ItemMeta, ItemStack, Key, Owner, Player, Text, World, scheduler, server,
};

use crate::cache::{ArmorSnapshot, ScriptGuiSession, ScriptRuntimeCache};
use crate::convert::{
    dynamic_to_json, dynamic_to_string_vec, dynamic_to_yaml, facing_unit_vector, game_mode_name,
    json_to_dynamic, map_bool, map_i64, map_pdc, map_str, yaml_to_dynamic,
};
use crate::storage::{VarStore, now_unix_ms};
use crate::util::{read_sandboxed_file, strip_color, translate_color, write_sandboxed_file};

/// Item snapshot returned by `held_item(uuid)` and `offhand_item(uuid)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemSnapshot {
    /// Item identifier (e.g. `minecraft:diamond_sword`).
    pub id: String,
    /// Custom display name (empty if none).
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Stack count.
    pub amount: i64,
    /// Optional integer CustomModelData value (0 if unset).
    pub custom_model_data: i64,
    /// Whether the item is unbreakable.
    pub unbreakable: bool,
    /// Cached string PDC entries (`key -> value`).
    pub pdc: HashMap<String, String>,
    /// Raw SNBT snapshot (empty if unavailable).
    pub snbt: String,
}

/// Flattens a JSON/SNBT text component string into clean text (preserving legacy `§` codes).
#[must_use]
pub fn parse_text_component_plain(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let mut out = String::new();
        flatten_json_text(&val, &mut out);
        return out;
    }
    unquote_snbt_string(trimmed)
}

/// Parses a `minecraft:lore` JSON or SNBT array string into clean per-line strings.
#[must_use]
pub fn parse_lore_component(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(trimmed)
    {
        return items
            .into_iter()
            .map(|v| {
                let mut s = String::new();
                flatten_json_text(&v, &mut s);
                s
            })
            .collect();
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut lines = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        let mut escape = false;
        let mut depth = 0usize;
        for ch in inner.chars() {
            if escape {
                cur.push(ch);
                escape = false;
                continue;
            }
            if let Some(q) = quote {
                if ch == '\\' {
                    cur.push(ch);
                    escape = true;
                } else if ch == q {
                    cur.push(ch);
                    quote = None;
                } else {
                    cur.push(ch);
                }
                continue;
            }
            match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    cur.push(ch);
                }
                '{' | '[' => {
                    depth += 1;
                    cur.push(ch);
                }
                '}' | ']' => {
                    depth = depth.saturating_sub(1);
                    cur.push(ch);
                }
                ',' if depth == 0 => {
                    let elem = cur.trim();
                    if !elem.is_empty() {
                        lines.push(parse_text_component_plain(elem));
                    }
                    cur.clear();
                }
                _ => cur.push(ch),
            }
        }
        let elem = cur.trim();
        if !elem.is_empty() {
            lines.push(parse_text_component_plain(elem));
        }
        return lines;
    }
    vec![parse_text_component_plain(trimmed)]
}

fn flatten_json_text(val: &serde_json::Value, out: &mut String) {
    match val {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if (trimmed.starts_with('{') || trimmed.starts_with('"'))
                && let Ok(nested) = serde_json::from_str::<serde_json::Value>(trimmed)
                && nested != *val
            {
                flatten_json_text(&nested, out);
                return;
            }
            out.push_str(s);
        }
        serde_json::Value::Object(map) => {
            if let Some(t) = map.get("text") {
                flatten_json_text(t, out);
            }
            if let Some(serde_json::Value::Array(extra)) = map.get("extra") {
                for item in extra {
                    flatten_json_text(item, out);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                flatten_json_text(item, out);
            }
        }
        _ => {}
    }
}

fn unquote_snbt_string(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    match next {
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        '"' => out.push('"'),
                        '\'' => out.push('\''),
                        '\\' => out.push('\\'),
                        other => out.push(other),
                    }
                }
            } else {
                out.push(c);
            }
        }
        let inner_trimmed = out.trim();
        if ((inner_trimmed.starts_with('"') && inner_trimmed.ends_with('"'))
            || (inner_trimmed.starts_with('{') && inner_trimmed.ends_with('}')))
            && let Ok(nested) = serde_json::from_str::<serde_json::Value>(inner_trimmed)
        {
            let mut flat = String::new();
            flatten_json_text(&nested, &mut flat);
            return flat;
        }
        return out;
    }
    trimmed.to_owned()
}

impl ItemSnapshot {
    /// Converts into a Rhai `Map` preserving `id`, `name`, `lore`, `amount`
    /// plus `custom_model_data`, `unbreakable`, `pdc`.
    pub fn to_dynamic(&self) -> Dynamic {
        let mut map = Map::new();
        map.insert("id".into(), Dynamic::from(self.id.clone()));
        map.insert("name".into(), Dynamic::from(self.name.clone()));
        let lore_arr: Vec<Dynamic> = self.lore.iter().cloned().map(Dynamic::from).collect();
        map.insert("lore".into(), Dynamic::from_array(lore_arr));
        map.insert("amount".into(), Dynamic::from(self.amount));
        map.insert(
            "custom_model_data".into(),
            Dynamic::from(self.custom_model_data),
        );
        map.insert("unbreakable".into(), Dynamic::from(self.unbreakable));
        let mut pdc_map = Map::new();
        for (k, v) in &self.pdc {
            pdc_map.insert(k.clone().into(), Dynamic::from(v.clone()));
        }
        map.insert("pdc".into(), Dynamic::from_map(pdc_map));
        Dynamic::from_map(map)
    }

    /// Snapshots a live Soulshale `ItemStack` (safe to call on owner thread).
    pub fn from_stack(stack: &ItemStack) -> Option<Self> {
        if stack.is_empty() {
            return None;
        }
        let id = stack.kind().and_then(Key::name).unwrap_or_default();
        if id.is_empty() || id == "minecraft:air" {
            return None;
        }
        let amount = i64::from(stack.count().unwrap_or(1));
        let name = stack
            .component("minecraft:custom_name")
            .ok()
            .map(|s| parse_text_component_plain(&s))
            .unwrap_or_default();
        let lore = stack
            .component("minecraft:lore")
            .ok()
            .map(|s| parse_lore_component(&s))
            .unwrap_or_default();
        let custom_model_data = stack
            .component("minecraft:custom_model_data")
            .ok()
            .and_then(|s| extract_first_number(&s))
            .unwrap_or(0);
        let unbreakable = stack
            .component("minecraft:unbreakable")
            .is_ok_and(|s| !s.is_empty());
        let mut pdc = HashMap::new();
        if let Ok(keys) = stack.data_keys() {
            for k in keys {
                if let Ok(Some(val)) = stack.get_data::<String>(&k) {
                    pdc.insert(k.clone(), val.clone());
                    if let Some((_, short)) = k.split_once(':') {
                        pdc.entry(short.to_owned()).or_insert(val);
                    }
                }
            }
        }
        let snbt = stack.to_snbt().unwrap_or_default();
        Some(Self {
            id,
            name,
            lore,
            amount,
            custom_model_data,
            unbreakable,
            pdc,
            snbt,
        })
    }
}

fn extract_first_number(snbt: &str) -> Option<i64> {
    let mut num = String::new();
    let mut started = false;
    for ch in snbt.chars() {
        if ch.is_ascii_digit() || (ch == '-' && !started) {
            num.push(ch);
            started = true;
        } else if started {
            break;
        }
    }
    num.parse::<i64>().ok()
}

/// Item specification passed from Rhai to `open_gui` and `give_item_ext`.
#[derive(Clone, Debug, Default)]
pub struct ItemSpec {
    /// Target GUI slot (used by `open_gui`).
    pub slot: u32,
    /// Item ID (e.g. `minecraft:diamond`).
    pub id: String,
    /// Stack amount (clamped 1..=64).
    pub amount: i64,
    /// Legacy-formatted display name.
    pub name: String,
    /// Lore lines.
    pub lore: Vec<String>,
    /// Optional CustomModelData integer.
    pub custom_model_data: Option<i64>,
    /// Whether to apply enchantment glint.
    pub glow: bool,
    /// Whether to set unbreakable.
    pub unbreakable: bool,
    /// Persistent data container string pairs `(key, value)`.
    pub pdc: Vec<(String, String)>,
}

impl ItemSpec {
    /// Parses a Rhai `Map` into an [`ItemSpec`].
    pub fn from_map(map: &Map) -> Self {
        let slot = u32::try_from(map_i64(map, "slot", 0).max(0)).unwrap_or(0);
        let id = map_str(map, "id");
        let amount = map_i64(map, "amount", 1).clamp(1, 64);
        let name = map_str(map, "name");
        let lore = map
            .get("lore")
            .map(dynamic_to_string_vec)
            .unwrap_or_default();
        let custom_model_data = map
            .get("custom_model_data")
            .and_then(crate::convert::dynamic_to_i64);
        let glow = map_bool(map, "glow", false);
        let unbreakable = map_bool(map, "unbreakable", false);
        let pdc = map_pdc(map, "pdc");
        Self {
            slot,
            id,
            amount,
            name,
            lore,
            custom_model_data,
            glow,
            unbreakable,
            pdc,
        }
    }

    /// Builds a live Soulshale `ItemStack` from this specification.
    pub fn build_stack(&self) -> Option<ItemStack> {
        let item_id = normalize_key_id(if self.id.is_empty() {
            "minecraft:stone"
        } else {
            &self.id
        });
        let count = u32::try_from(self.amount.clamp(1, 64)).unwrap_or(1);
        let stack = ItemStack::of(&item_id, count).ok()?;

        let mut meta = ItemMeta::new();
        if !self.name.is_empty() {
            meta = meta.name(text_from_legacy(&self.name));
        }
        if !self.lore.is_empty() {
            let lines: Vec<Text> = self.lore.iter().map(|l| text_from_legacy(l)).collect();
            meta = meta.lore(lines);
        }
        if let Some(cmd) = self.custom_model_data {
            meta = meta.custom_model_data(cmd as f32);
        }
        if self.glow {
            meta = meta.glint(true);
        }
        if self.unbreakable {
            meta = meta.unbreakable();
        }
        for (comp_name, comp_snbt) in meta.components() {
            let _ = stack.set_component(&comp_name, &comp_snbt);
        }
        for (k, v) in &self.pdc {
            let _ = stack.put_data(k, v.clone());
        }
        Some(stack)
    }
}

/// Entity snapshot returned by `entities_near`.
#[derive(Clone, Debug, PartialEq)]
pub struct EntitySnapshot {
    /// Entity UUID string.
    pub uuid: String,
    /// Entity type identifier (e.g. `minecraft:zombie`).
    pub entity_type: String,
    /// World X coordinate.
    pub x: f64,
    /// World Y coordinate.
    pub y: f64,
    /// World Z coordinate.
    pub z: f64,
    /// Distance from query center.
    pub dist: f64,
}

impl EntitySnapshot {
    /// Converts into a Rhai `Map` with keys `uuid`, `type`, `x`, `y`, `z`, `dist`.
    pub fn to_dynamic(&self) -> Dynamic {
        let mut map = Map::new();
        map.insert("uuid".into(), Dynamic::from(self.uuid.clone()));
        map.insert("type".into(), Dynamic::from(self.entity_type.clone()));
        map.insert("x".into(), Dynamic::from(self.x));
        map.insert("y".into(), Dynamic::from(self.y));
        map.insert("z".into(), Dynamic::from(self.z));
        map.insert("dist".into(), Dynamic::from(self.dist));
        Dynamic::from_map(map)
    }
}

/// Target block hit returned by `target_block`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetBlockSnapshot {
    /// World name.
    pub world: String,
    /// Block X coordinate.
    pub x: i64,
    /// Block Y coordinate.
    pub y: i64,
    /// Block Z coordinate.
    pub z: i64,
    /// Block identifier (e.g. `minecraft:stone`).
    pub block: String,
}

impl TargetBlockSnapshot {
    /// Converts into a Rhai `Map` with keys `world`, `x`, `y`, `z`, `block`.
    pub fn to_dynamic(&self) -> Dynamic {
        let mut map = Map::new();
        map.insert("world".into(), Dynamic::from(self.world.clone()));
        map.insert("x".into(), Dynamic::from(self.x));
        map.insert("y".into(), Dynamic::from(self.y));
        map.insert("z".into(), Dynamic::from(self.z));
        map.insert("block".into(), Dynamic::from(self.block.clone()));
        Dynamic::from_map(map)
    }
}

/// Player position snapshot returned by `player_pos(uuid)`.
#[derive(Clone, Debug, PartialEq)]
pub struct PosSnapshot {
    /// World name.
    pub world: String,
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
    /// Yaw angle.
    pub yaw: f64,
    /// Pitch angle.
    pub pitch: f64,
}

impl PosSnapshot {
    /// Converts into a Rhai `Map` with keys `world`, `x`, `y`, `z`, `yaw`, `pitch`.
    pub fn to_dynamic(&self) -> Dynamic {
        let mut map = Map::new();
        map.insert("world".into(), Dynamic::from(self.world.clone()));
        map.insert("x".into(), Dynamic::from(self.x));
        map.insert("y".into(), Dynamic::from(self.y));
        map.insert("z".into(), Dynamic::from(self.z));
        map.insert("yaw".into(), Dynamic::from(self.yaw));
        map.insert("pitch".into(), Dynamic::from(self.pitch));
        Dynamic::from_map(map)
    }
}

/// Abstraction over server operations exposed to `.rhai` scripts.
pub trait HostBridge: Send + Sync + std::fmt::Debug {
    // --- Messaging & Feedback ---
    fn send_msg(&self, uuid: &str, text: &str);
    fn send_actionbar(&self, uuid: &str, text: &str);
    fn send_title(&self, uuid: &str, title: &str, sub: &str);
    fn broadcast(&self, text: &str);
    fn play_sound(&self, uuid: &str, sound: &str, vol: f64, pitch: f64);
    fn spawn_particle(&self, world: &str, x: f64, y: f64, z: f64, particle: &str, count: i64);
    #[allow(clippy::too_many_arguments)]
    fn spawn_particle_ext(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        particle: &str,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
        speed: f64,
    );
    #[allow(clippy::too_many_arguments)]
    fn spawn_dust_particle(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        r: i64,
        g: i64,
        b: i64,
        size: f64,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
    );
    #[allow(clippy::too_many_arguments)]
    fn player_spawn_particle(
        &self,
        uuid: &str,
        x: f64,
        y: f64,
        z: f64,
        particle: &str,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
        speed: f64,
    );

    // --- Players & World ---
    fn online_players(&self) -> Vec<String>;
    fn player_name(&self, uuid: &str) -> String;
    fn player_pos(&self, uuid: &str) -> Option<PosSnapshot>;
    fn player_world(&self, uuid: &str) -> String;
    fn player_has_perm(&self, uuid: &str, perm: &str) -> bool;
    fn player_is_sneaking(&self, uuid: &str) -> bool;
    fn player_is_op(&self, uuid: &str) -> bool;
    fn player_is_gliding(&self, _uuid: &str) -> bool {
        false
    }
    fn player_is_on_ground(&self, _uuid: &str) -> bool {
        false
    }
    fn player_is_flying(&self, _uuid: &str) -> bool {
        false
    }
    fn player_allow_flight(&self, _uuid: &str) -> bool {
        false
    }
    fn set_allow_flight(&self, _uuid: &str, _allow: bool) {}
    fn set_flying(&self, _uuid: &str, _flying: bool) {}
    fn set_freeze_ticks(&self, _uuid: &str, _ticks: i64) {}
    fn fish_hook(&self, _uuid: &str) -> String {
        String::new()
    }
    fn set_item_lore(&self, _uuid: &str, _lore: &str) {}
    fn http_post_json(&self, _url: &str, _json_body: &str) -> bool {
        false
    }
    fn held_item(&self, uuid: &str) -> Option<ItemSnapshot>;
    fn offhand_item(&self, uuid: &str) -> Option<ItemSnapshot>;
    fn player_armor(&self, uuid: &str) -> ArmorSnapshot;
    fn player_health(&self, uuid: &str) -> f64;
    fn player_max_health(&self, uuid: &str) -> f64;
    fn set_health(&self, uuid: &str, hp: f64);
    fn player_food(&self, uuid: &str) -> i64;
    fn set_food(&self, uuid: &str, food: i64);
    fn player_gamemode(&self, uuid: &str) -> String;
    fn extinguish(&self, uuid: &str);
    fn set_fire_ticks(&self, uuid: &str, ticks: i64);
    fn set_velocity(&self, uuid: &str, vx: f64, vy: f64, vz: f64);
    fn teleport(&self, uuid: &str, world: &str, x: f64, y: f64, z: f64);
    fn heal(&self, uuid: &str, amount: f64);
    fn damage(&self, uuid: &str, amount: f64);
    fn damage_entity(&self, entity_uuid: &str, amount: f64);
    fn give_item(&self, uuid: &str, id: &str, amount: i64, name: &str, lore: &str);
    fn give_item_ext(&self, uuid: &str, spec: ItemSpec);
    fn set_held_pdc(&self, uuid: &str, key: &str, val: &str);
    fn remove_held(&self, uuid: &str, amount: i64);
    fn set_block(&self, world: &str, x: i64, y: i64, z: i64, block: &str);
    fn get_block(&self, world: &str, x: i64, y: i64, z: i64) -> String;
    fn give_effect(&self, uuid: &str, effect: &str, secs: i64, amp: i64);
    fn kick(&self, uuid: &str, reason: &str);
    fn run_console(&self, cmd: &str);
    fn run_player(&self, uuid: &str, cmd: &str);

    // --- Chest GUI (`skript-gui` replacement) ---
    fn open_gui(&self, uuid: &str, title: &str, rows: i64, items: Vec<ItemSpec>, click_fn: &str);
    fn close_gui(&self, uuid: &str);

    // --- Entities & Projectiles ---
    fn entities_near(&self, world: &str, x: f64, y: f64, z: f64, radius: f64) -> Vec<EntitySnapshot>;
    #[allow(clippy::too_many_arguments)]
    fn spawn_entity(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        entity_type: &str,
        name: &str,
        health: f64,
    ) -> String;
    fn launch_projectile(&self, uuid: &str, entity_type: &str, speed: f64) -> String;
    fn entity_set_velocity(&self, entity_uuid: &str, vx: f64, vy: f64, vz: f64);
    fn entity_teleport(&self, entity_uuid: &str, world: &str, x: f64, y: f64, z: f64);
    fn entity_remove(&self, entity_uuid: &str);

    // --- Raycast ---
    fn target_block(&self, uuid: &str, max_dist: f64) -> Option<TargetBlockSnapshot>;

    // --- Economy ---
    fn eco_balance(&self, uuid: &str) -> f64;
    fn eco_withdraw(&self, uuid: &str, amount: f64) -> bool;
    fn eco_deposit(&self, uuid: &str, amount: f64) -> bool;

    // --- Logging ---
    fn log_info(&self, msg: &str);
    fn log_warn(&self, msg: &str);
}

/// Parses a dashed or undashed UUID string into a `soulshale_abi::Uuid`.
pub fn parse_uuid(input: &str) -> Option<Uuid> {
    let parsed = uuid::Uuid::parse_str(input.trim()).ok()?;
    Some(Uuid::from_u128(parsed.as_u128()))
}

/// Formats a `soulshale_abi::Uuid` as a canonical hyphenated UUID string.
pub fn format_uuid(uuid: Uuid) -> String {
    uuid::Uuid::from_u128(uuid.to_u128()).hyphenated().to_string()
}

/// Resolves a `soulshale_abi::WorldHandle` to its folder/dimension name.
pub fn resolve_world_name(handle: soulshale_abi::WorldHandle) -> String {
    let mut name = String::new();
    let _ = World(handle).info(|info| {
        if !info.folder.ptr.is_null() && info.folder.len > 0 {
            // SAFETY: Host guarantees `info.folder` bytes are valid for the duration of this closure.
            let bytes = unsafe { std::slice::from_raw_parts(info.folder.ptr, info.folder.len) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                name = s.to_owned();
            }
        }
    });
    name
}

/// Production [`HostBridge`] backed by Soulshale SDK 1.3.
#[derive(Debug)]
pub struct SoulshaleHostBridge {
    cache: Arc<ScriptRuntimeCache>,
}

impl SoulshaleHostBridge {
    /// Creates a new Soulshale host bridge sharing `cache`.
    pub fn new(cache: Arc<ScriptRuntimeCache>) -> Self {
        Self { cache }
    }

    /// Returns the shared live runtime cache.
    pub fn cache(&self) -> &Arc<ScriptRuntimeCache> {
        &self.cache
    }
}

/// Refreshes a player's cached equipment & stats from an active entity-owner context.
pub fn refresh_player_cache(cache: &ScriptRuntimeCache, ctx: &Ctx<'_>, uuid: Uuid) {
    let uuid_str = format_uuid(uuid);
    let ent = ctx.entity(uuid);
    let held = ent
        .slot("weapon.mainhand")
        .ok()
        .and_then(|s| ItemSnapshot::from_stack(&s));
    let offhand = ent
        .slot("weapon.offhand")
        .ok()
        .and_then(|s| ItemSnapshot::from_stack(&s));
    let armor = ArmorSnapshot {
        helmet: ent
            .slot("armor.head")
            .ok()
            .and_then(|s| ItemSnapshot::from_stack(&s)),
        chestplate: ent
            .slot("armor.chest")
            .ok()
            .and_then(|s| ItemSnapshot::from_stack(&s)),
        leggings: ent
            .slot("armor.legs")
            .ok()
            .and_then(|s| ItemSnapshot::from_stack(&s)),
        boots: ent
            .slot("armor.feet")
            .ok()
            .and_then(|s| ItemSnapshot::from_stack(&s)),
    };
    let health = ent.health().unwrap_or(20.0);
    let max_health = ent.max_health().unwrap_or(20.0);
    let food = ent
        .get(soulshale_abi::entities::prop::PLAYER_FOOD)
        .ok()
        .and_then(|v| match v {
            soulshale_plugin::Value::Int(i) => Some(i),
            _ => None,
        })
        .unwrap_or(20);
    let gamemode = Player::new(uuid)
        .info()
        .map(|i| game_mode_name(i.game_mode).to_owned())
        .unwrap_or_else(|_| "survival".to_owned());
    let read_bool = |prop_id: u32| -> bool {
        matches!(
            ent.get(prop_id),
            Ok(soulshale_plugin::Value::Bool(true)) | Ok(soulshale_plugin::Value::Int(1))
        )
    };
    let is_gliding = read_bool(soulshale_abi::entities::prop::GLIDING);
    let is_on_ground = read_bool(soulshale_abi::entities::prop::ON_GROUND);
    let is_flying = read_bool(soulshale_abi::entities::prop::PLAYER_FLYING);
    let allow_flight = read_bool(soulshale_abi::entities::prop::PLAYER_MAY_FLY);
    let fishing_hook = match ent.get(soulshale_abi::entities::prop::PLAYER_FISHING) {
        Ok(soulshale_plugin::Value::Uuid(u)) if u != soulshale_abi::Uuid::NIL => {
            Some(format_uuid(u))
        }
        _ => None,
    };
    let mut entry = cache.players.entry(uuid_str).or_default();
    entry.held_item = held;
    entry.offhand_item = offhand;
    entry.armor = armor;
    entry.is_gliding = is_gliding;
    entry.is_on_ground = is_on_ground;
    entry.is_flying = is_flying;
    entry.allow_flight = allow_flight;
    entry.fishing_hook = fishing_hook;
    entry.health = health;
    entry.max_health = max_health;
    entry.food = food;
    entry.gamemode = gamemode;
}

/// Schedules an asynchronous refresh of a player's cache on their entity owner thread.
pub fn schedule_refresh_player_cache(cache: &Arc<ScriptRuntimeCache>, uuid: Uuid) {
    let cache = Arc::clone(cache);
    let _ = scheduler::run_on(Owner::Entity(uuid), 0, move |ctx| {
        refresh_player_cache(&cache, ctx, uuid);
        Ok(())
    });
}

fn text_from_legacy(raw: &str) -> Text {
    let translated = translate_color(raw);
    Text::legacy(&translated)
}

fn normalize_key_id(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.contains(':') {
        trimmed.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", trimmed.to_ascii_lowercase())
    }
}

fn with_entity_ctx(uuid: Uuid, f: impl FnOnce(&Ctx<'_>, Uuid) + Send + 'static) {
    let _ = scheduler::run_on(Owner::Entity(uuid), 0, move |ctx| {
        f(ctx, uuid);
        Ok(())
    });
}

fn with_world_ctx(world_name: &str, f: impl FnOnce(&Ctx<'_>, World) + Send + 'static) {
    let Ok(world) = World::find(world_name) else {
        return;
    };
    let _ = scheduler::run_on(Owner::World(world.0), 0, move |ctx| {
        f(ctx, world);
        Ok(())
    });
}

impl HostBridge for SoulshaleHostBridge {
    fn send_msg(&self, uuid: &str, text: &str) {
        if let Some(u) = parse_uuid(uuid) {
            let _ = Player::new(u).send(text_from_legacy(text));
        }
    }

    fn send_actionbar(&self, uuid: &str, text: &str) {
        if let Some(u) = parse_uuid(uuid) {
            let _ = Player::new(u).action_bar(text_from_legacy(text));
        }
    }

    fn send_title(&self, uuid: &str, title: &str, sub: &str) {
        if let Some(u) = parse_uuid(uuid) {
            let t = text_from_legacy(title);
            let s = text_from_legacy(sub);
            let _ = Player::new(u).title(&t, &s, 10, 60, 10);
        }
    }

    fn broadcast(&self, text: &str) {
        let _ = server::broadcast(text_from_legacy(text));
    }

    fn play_sound(&self, uuid: &str, sound: &str, vol: f64, pitch: f64) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let player = Player::new(u);
        let pos = player
            .position()
            .map(|p| p.pos)
            .unwrap_or(Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            });
        let sound_id = normalize_key_id(sound);
        let _ = player.sound(
            &sound_id,
            soulshale_abi::players::sound_source::MASTER,
            pos,
            vol as f32,
            pitch as f32,
        );
    }

    fn spawn_particle(&self, world: &str, x: f64, y: f64, z: f64, particle: &str, count: i64) {
        self.spawn_particle_ext(world, x, y, z, particle, count, 0.1, 0.1, 0.1, 0.05);
    }

    fn spawn_particle_ext(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        particle: &str,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
        speed: f64,
    ) {
        let Ok(w) = World::find(world) else {
            return;
        };
        let particle_id = normalize_key_id(particle);
        let pos = Vec3 { x, y, z };
        let delta = Vec3 {
            x: dx,
            y: dy,
            z: dz,
        };
        let cnt = i32::try_from(count.clamp(1, 512)).unwrap_or(1);
        let spd = speed as f32;
        if let Ok(players) = Player::online() {
            for p in players {
                if let Ok(info) = p.info()
                    && World(info.world) == w
                {
                    let _ = p.particles(&particle_id, pos, delta, spd, cnt);
                }
            }
        }
    }

    fn spawn_dust_particle(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        r: i64,
        g: i64,
        b: i64,
        size: f64,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
    ) {
        let rc = (r.clamp(0, 255) as f64) / 255.0;
        let gc = (g.clamp(0, 255) as f64) / 255.0;
        let bc = (b.clamp(0, 255) as f64) / 255.0;
        let scale = size.clamp(0.01, 4.0);
        // Soulshale particle API accepts Vanilla particle command syntax; pass SNBT/dust descriptor
        // and fall back cleanly to `minecraft:dust` if rejected.
        let dust_spec = format!("minecraft:dust{{color:[{rc:.3},{gc:.3},{bc:.3}],scale:{scale:.2}}}");
        let Ok(w) = World::find(world) else {
            return;
        };
        let pos = Vec3 { x, y, z };
        let delta = Vec3 {
            x: dx,
            y: dy,
            z: dz,
        };
        let cnt = i32::try_from(count.clamp(1, 512)).unwrap_or(1);
        if let Ok(players) = Player::online() {
            for p in players {
                if let Ok(info) = p.info()
                    && World(info.world) == w
                    && p.particles(&dust_spec, pos, delta, 0.0, cnt).is_err()
                {
                    let _ = p.particles("minecraft:dust", pos, delta, 0.0, cnt);
                }
            }
        }
    }

    fn player_spawn_particle(
        &self,
        uuid: &str,
        x: f64,
        y: f64,
        z: f64,
        particle: &str,
        count: i64,
        dx: f64,
        dy: f64,
        dz: f64,
        speed: f64,
    ) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let particle_id = normalize_key_id(particle);
        let pos = Vec3 { x, y, z };
        let delta = Vec3 {
            x: dx,
            y: dy,
            z: dz,
        };
        let cnt = i32::try_from(count.clamp(1, 512)).unwrap_or(1);
        let _ = Player::new(u).particles(&particle_id, pos, delta, speed as f32, cnt);
    }

    fn online_players(&self) -> Vec<String> {
        Player::online()
            .unwrap_or_default()
            .into_iter()
            .map(|p| format_uuid(p.uuid()))
            .collect()
    }

    fn player_name(&self, uuid: &str) -> String {
        parse_uuid(uuid)
            .and_then(|u| Player::new(u).name().ok())
            .unwrap_or_default()
    }

    fn player_pos(&self, uuid: &str) -> Option<PosSnapshot> {
        let u = parse_uuid(uuid)?;
        let p = Player::new(u).position().ok()?;
        let world = resolve_world_name(p.world);
        Some(PosSnapshot {
            world,
            x: p.pos.x,
            y: p.pos.y,
            z: p.pos.z,
            yaw: f64::from(p.yaw),
            pitch: f64::from(p.pitch),
        })
    }

    fn player_world(&self, uuid: &str) -> String {
        parse_uuid(uuid)
            .and_then(|u| Player::new(u).info().ok())
            .map(|info| resolve_world_name(info.world))
            .unwrap_or_default()
    }

    fn player_has_perm(&self, uuid: &str, perm: &str) -> bool {
        parse_uuid(uuid)
            .and_then(|u| Player::new(u).has_permission(perm).ok())
            .unwrap_or(false)
    }

    fn player_is_sneaking(&self, uuid: &str) -> bool {
        self.cache
            .players
            .get(uuid)
            .is_some_and(|e| e.is_sneaking)
    }

    fn player_is_op(&self, uuid: &str) -> bool {
        parse_uuid(uuid)
            .and_then(|u| Player::new(u).info().ok())
            .is_some_and(|info| info.op_level >= 2)
    }

    fn held_item(&self, uuid: &str) -> Option<ItemSnapshot> {
        self.cache.players.get(uuid).and_then(|e| e.held_item.clone())
    }

    fn offhand_item(&self, uuid: &str) -> Option<ItemSnapshot> {
        self.cache
            .players
            .get(uuid)
            .and_then(|e| e.offhand_item.clone())
    }

    fn player_armor(&self, uuid: &str) -> ArmorSnapshot {
        self.cache
            .players
            .get(uuid)
            .map(|e| e.armor.clone())
            .unwrap_or_default()
    }

    fn player_health(&self, uuid: &str) -> f64 {
        self.cache
            .players
            .get(uuid)
            .map_or(20.0, |e| e.health)
    }

    fn player_max_health(&self, uuid: &str) -> f64 {
        self.cache
            .players
            .get(uuid)
            .map_or(20.0, |e| e.max_health)
    }

    fn set_health(&self, uuid: &str, hp: f64) {
        if let Some(u) = parse_uuid(uuid) {
            let cache = Arc::clone(&self.cache);
            let target = hp.max(0.0);
            with_entity_ctx(u, move |ctx, id| {
                let ent = ctx.entity(id);
                let max = ent.max_health().unwrap_or(20.0);
                let clamped = target.min(max);
                let _ = ent.set_health(clamped);
                cache.set_health(&format_uuid(id), clamped, Some(max));
            });
        }
    }

    fn player_food(&self, uuid: &str) -> i64 {
        self.cache.players.get(uuid).map_or(20, |e| e.food)
    }

    fn set_food(&self, uuid: &str, food: i64) {
        if let Some(u) = parse_uuid(uuid) {
            let clamped = food.clamp(0, 20);
            let cache = Arc::clone(&self.cache);
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set(
                    soulshale_abi::entities::prop::PLAYER_FOOD,
                    &soulshale_plugin::Value::Int(clamped),
                );
                cache.set_food(&format_uuid(id), clamped);
            });
        }
    }

    fn player_gamemode(&self, uuid: &str) -> String {
        parse_uuid(uuid)
            .and_then(|u| Player::new(u).info().ok())
            .map(|i| game_mode_name(i.game_mode).to_owned())
            .or_else(|| self.cache.players.get(uuid).map(|e| e.gamemode.clone()))
            .unwrap_or_else(|| "survival".to_owned())
    }

    fn extinguish(&self, uuid: &str) {
        self.set_fire_ticks(uuid, 0);
    }

    fn set_fire_ticks(&self, uuid: &str, ticks: i64) {
        if let Some(u) = parse_uuid(uuid) {
            let clamped = ticks.max(0);
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set(
                    soulshale_abi::entities::prop::FIRE_TICKS,
                    &soulshale_plugin::Value::Int(clamped),
                );
            });
        }
    }

    fn set_velocity(&self, uuid: &str, vx: f64, vy: f64, vz: f64) {
        if let Some(u) = parse_uuid(uuid) {
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set_velocity(Vec3 {
                    x: vx,
                    y: vy,
                    z: vz,
                });
            });
        }
    }

    fn teleport(&self, uuid: &str, world: &str, x: f64, y: f64, z: f64) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let Ok(w) = World::find(world) else {
            return;
        };
        let loc = Location {
            world: w.0,
            pos: Vec3 { x, y, z },
            yaw: 0.0,
            pitch: 0.0,
        };
        let _ = Player::new(u).move_to(&loc);
    }

    fn heal(&self, uuid: &str, amount: f64) {
        if let Some(u) = parse_uuid(uuid) {
            with_entity_ctx(u, move |ctx, id| {
                let ent = ctx.entity(id);
                if let (Ok(cur), Ok(max)) = (ent.health(), ent.max_health()) {
                    let target = (cur + amount.max(0.0)).min(max);
                    let _ = ent.set_health(target);
                }
            });
        }
    }

    fn damage(&self, uuid: &str, amount: f64) {
        self.damage_entity(uuid, amount);
    }

    fn damage_entity(&self, entity_uuid: &str, amount: f64) {
        if let Some(u) = parse_uuid(entity_uuid) {
            with_entity_ctx(u, move |ctx, id| {
                let ent = ctx.entity(id);
                if let Ok(cur) = ent.health() {
                    let target = (cur - amount.max(0.0)).max(0.0);
                    let _ = ent.set_health(target);
                }
            });
        }
    }

    fn give_item(&self, uuid: &str, id: &str, amount: i64, name: &str, lore: &str) {
        let spec = ItemSpec {
            slot: 0,
            id: id.to_owned(),
            amount,
            name: name.to_owned(),
            lore: if lore.is_empty() {
                Vec::new()
            } else {
                lore.split('|').map(str::to_owned).collect()
            },
            custom_model_data: None,
            glow: false,
            unbreakable: false,
            pdc: Vec::new(),
        };
        self.give_item_ext(uuid, spec);
    }

    fn give_item_ext(&self, uuid: &str, spec: ItemSpec) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let cache = Arc::clone(&self.cache);
        with_entity_ctx(u, move |ctx, player_id| {
            let Some(stack) = spec.build_stack() else {
                return;
            };
            let _ = ctx.player(player_id).give(&stack);
            refresh_player_cache(&cache, ctx, player_id);
        });
    }

    fn set_held_pdc(&self, uuid: &str, key: &str, val: &str) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let k = key.to_owned();
        let v = val.to_owned();
        let cache = Arc::clone(&self.cache);
        with_entity_ctx(u, move |ctx, player_id| {
            let ent = ctx.entity(player_id);
            let Ok(stack) = ent.slot("weapon.mainhand") else {
                return;
            };
            if stack.is_empty() {
                return;
            }
            let _ = stack.put_data(&k, v);
            let _ = ent.set_slot("weapon.mainhand", &stack);
            refresh_player_cache(&cache, ctx, player_id);
        });
    }

    fn remove_held(&self, uuid: &str, amount: i64) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let take = u32::try_from(amount.max(1)).unwrap_or(1);
        with_entity_ctx(u, move |ctx, player_id| {
            let ent = ctx.entity(player_id);
            let Ok(stack) = ent.slot("weapon.mainhand") else {
                return;
            };
            if stack.is_empty() {
                return;
            }
            let cur = stack.count().unwrap_or(0);
            if cur <= take {
                let _ = stack.set_count(0);
                let _ = ent.set_slot("weapon.mainhand", &stack);
            } else {
                let _ = stack.set_count(cur - take);
                let _ = ent.set_slot("weapon.mainhand", &stack);
            }
        });
    }

    fn set_block(&self, world: &str, x: i64, y: i64, z: i64, block: &str) {
        let block_text = block.to_owned();
        if self.cache.block_cache.len() >= MAX_BLOCK_CACHE_ENTRIES {
            self.cache.block_cache.clear();
        }
        self.cache
            .block_cache
            .insert((world.to_owned(), x, y, z), block_text.clone());
        let bp = BlockPos {
            x: i32::try_from(x).unwrap_or(0),
            y: i32::try_from(y).unwrap_or(0),
            z: i32::try_from(z).unwrap_or(0),
        };
        with_world_ctx(world, move |ctx, w| {
            if let Ok(state) = soulshale_plugin::BlockState::parse(&block_text) {
                let _ = ctx.world(w.0).set_block(bp, state);
            }
        });
    }

    fn get_block(&self, world: &str, x: i64, y: i64, z: i64) -> String {
        self.cache
            .block_cache
            .get(&(world.to_owned(), x, y, z))
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    fn give_effect(&self, uuid: &str, effect: &str, secs: i64, amp: i64) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let effect_id = normalize_key_id(effect);
        let duration_ticks = i32::try_from(secs.clamp(0, 1_000_000).saturating_mul(20)).unwrap_or(200);
        let amplifier = i32::try_from(amp.clamp(0, 255)).unwrap_or(0);
        with_entity_ctx(u, move |ctx, id| {
            if let Ok(key) = soulshale_plugin::Key::of(&effect_id) {
                let _ = ctx.entity(id).add_effect(key, duration_ticks, amplifier, 0);
            }
        });
    }

    fn kick(&self, uuid: &str, reason: &str) {
        if let Some(u) = parse_uuid(uuid) {
            let _ = Player::new(u).kick(text_from_legacy(reason));
        }
    }

    fn run_console(&self, cmd: &str) {
        // Defer onto the global scheduler so calling `run_console` inside an event or
        // player-command handler never triggers Soulshale's `Refused::Reentered` guard.
        let line = cmd.trim_start_matches('/').to_owned();
        let _ = scheduler::run_on(Owner::Global, 0, move |_ctx| {
            let _ = soulshale_plugin::run_console(&line);
            Ok(())
        });
    }

    fn player_is_gliding(&self, uuid: &str) -> bool {
        self.cache.players.get(uuid).is_some_and(|e| e.is_gliding)
    }

    fn player_is_on_ground(&self, uuid: &str) -> bool {
        self.cache.players.get(uuid).is_some_and(|e| e.is_on_ground)
    }

    fn player_is_flying(&self, uuid: &str) -> bool {
        self.cache.players.get(uuid).is_some_and(|e| e.is_flying)
    }

    fn player_allow_flight(&self, uuid: &str) -> bool {
        self.cache.players.get(uuid).is_some_and(|e| e.allow_flight)
    }

    fn set_allow_flight(&self, uuid: &str, allow: bool) {
        if let Some(u) = parse_uuid(uuid) {
            let cache = Arc::clone(&self.cache);
            let key = uuid.to_owned();
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set(
                    soulshale_abi::entities::prop::PLAYER_MAY_FLY,
                    &soulshale_plugin::Value::Bool(allow),
                );
                if let Some(mut e) = cache.players.get_mut(&key) {
                    e.allow_flight = allow;
                }
            });
        }
    }

    fn set_flying(&self, uuid: &str, flying: bool) {
        if let Some(u) = parse_uuid(uuid) {
            let cache = Arc::clone(&self.cache);
            let key = uuid.to_owned();
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set(
                    soulshale_abi::entities::prop::PLAYER_FLYING,
                    &soulshale_plugin::Value::Bool(flying),
                );
                if let Some(mut e) = cache.players.get_mut(&key) {
                    e.is_flying = flying;
                }
            });
        }
    }

    fn set_freeze_ticks(&self, uuid: &str, ticks: i64) {
        if let Some(u) = parse_uuid(uuid) {
            let clamped = ticks.max(0);
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).set(
                    soulshale_abi::entities::prop::FREEZE_TICKS,
                    &soulshale_plugin::Value::Int(clamped),
                );
            });
        }
    }

    fn fish_hook(&self, uuid: &str) -> String {
        self.cache
            .players
            .get(uuid)
            .and_then(|e| e.fishing_hook.clone())
            .unwrap_or_default()
    }

    fn set_item_lore(&self, uuid: &str, lore: &str) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let lore_lines: Vec<Text> = lore
            .split('|')
            .filter(|l| !l.is_empty())
            .map(text_from_legacy)
            .collect();
        let meta = ItemMeta::new().lore(lore_lines);
        let lore_comp = meta
            .components()
            .into_iter()
            .find(|(k, _)| k == "minecraft:lore")
            .map(|(_, v)| v);
        let cache = Arc::clone(&self.cache);
        with_entity_ctx(u, move |ctx, player_id| {
            let ent = ctx.entity(player_id);
            let Ok(stack) = ent.slot("weapon.mainhand") else {
                return;
            };
            if stack.is_empty() {
                return;
            }
            if let Some(ref snbt) = lore_comp {
                let _ = stack.set_component("minecraft:lore", snbt);
            }
            let _ = ent.change_slot("weapon.mainhand", &stack);
            refresh_player_cache(&cache, ctx, player_id);
        });
    }

    fn http_post_json(&self, url: &str, json_body: &str) -> bool {
        let target = url.trim();
        if !(target.starts_with("https://") || target.starts_with("http://")) {
            soulshale_plugin::warn!("scriptcore: http_post_json rejected non-HTTP(S) URL");
            return false;
        }
        let url_owned = target.to_owned();
        let body_owned = json_body.to_owned();
        std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(client) = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(5))
                    .build()
                else {
                    return;
                };
                if let Err(err) = client
                    .post(&url_owned)
                    .header("Content-Type", "application/json")
                    .body(body_owned)
                    .send()
                    .await
                {
                    soulshale_plugin::warn!("scriptcore: http_post_json failed: {err}");
                }
            });
        });
        true
    }

    fn run_player(&self, uuid: &str, cmd: &str) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let line = cmd.trim_start_matches('/').to_owned();
        with_entity_ctx(u, move |ctx, player_id| {
            if let Ok(info) = Player::new(player_id).info() {
                let _ = ctx
                    .world(info.world)
                    .run_command(soulshale_plugin::Sender::Player(player_id), &line);
            }
        });
    }

    // --- Chest GUI (`skript-gui` replacement) ---
    fn open_gui(&self, uuid: &str, title: &str, rows: i64, items: Vec<ItemSpec>, click_fn: &str) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        let rows_u = u32::try_from(rows.clamp(1, 6)).unwrap_or(3);
        let top_size = rows_u * 9;
        let title = title.to_owned();
        let click_fn = click_fn.trim().to_owned();
        let cache = Arc::clone(&self.cache);
        let menu_type = format!("minecraft:generic_9x{rows_u}");
        with_entity_ctx(u, move |ctx, player_id| {
            let mut menu = soulshale_plugin::Menu::chest(rows_u, text_from_legacy(&title));
            for spec in &items {
                if spec.slot < top_size
                    && let Some(stack) = spec.build_stack()
                {
                    menu = menu.set(spec.slot, stack);
                }
            }
            if let Ok(cid) = ctx.player(player_id).open(&menu) {
                let session = ScriptGuiSession { click_fn, top_size };
                cache
                    .guis
                    .open(player_id, cid, "script_gui", menu_type, session.clone());
                cache
                    .gui_by_uuid
                    .insert(format_uuid(player_id), (cid, session));
            }
        });
    }

    fn close_gui(&self, uuid: &str) {
        let Some(u) = parse_uuid(uuid) else {
            return;
        };
        self.cache.guis.close(u);
        self.cache.gui_by_uuid.remove(uuid);
        with_entity_ctx(u, move |ctx, player_id| {
            let _ = ctx.player(player_id).close_menu();
        });
    }

    // --- Entities & Projectiles ---
    fn entities_near(&self, world: &str, x: f64, y: f64, z: f64, radius: f64) -> Vec<EntitySnapshot> {
        let r = radius.max(0.0);
        let r_sq = r * r;
        let mut out = Vec::new();
        for entry in self.cache.mock_entities.iter() {
            let (ew, et, ex, ey, ez) = entry.value();
            if ew == world {
                let dx = ex - x;
                let dy = ey - y;
                let dz = ez - z;
                let d_sq = dx * dx + dy * dy + dz * dz;
                if d_sq <= r_sq {
                    out.push(EntitySnapshot {
                        uuid: entry.key().clone(),
                        entity_type: et.clone(),
                        x: *ex,
                        y: *ey,
                        z: *ez,
                        dist: d_sq.sqrt(),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.dist.partial_cmp(&b.dist).unwrap_or(std::cmp::Ordering::Equal));
        out
    }

    fn spawn_entity(
        &self,
        world: &str,
        x: f64,
        y: f64,
        z: f64,
        entity_type: &str,
        name: &str,
        health: f64,
    ) -> String {
        let Ok(w) = World::find(world) else {
            return String::new();
        };
        let key_str = normalize_key_id(entity_type);
        let Ok(kind) = Key::of(&key_str) else {
            return String::new();
        };
        let name = name.to_owned();
        let target_hp = health;
        let world_handle = w.0;
        // Avoid blocking for 50ms when already running on an event/world callback thread.
        let scheduled = scheduler::run_on(Owner::World(world_handle), 0, move |ctx| {
            let pos = Vec3 { x, y, z };
            if let Ok(uuid) = ctx.world(world_handle).spawn(kind, pos, 0.0, 0.0, "") {
                let ent = ctx.entity(uuid);
                if !name.is_empty() {
                    let _ = ent.set_name(&text_from_legacy(&name));
                }
                if target_hp > 0.0 && target_hp.is_finite() {
                    let _ = ent.set_health(target_hp);
                }
            }
            Ok(())
        });
        if scheduled.is_err() {
            return String::new();
        }
        String::new()
    }

    fn launch_projectile(&self, uuid: &str, entity_type: &str, speed: f64) -> String {
        let Some(u) = parse_uuid(uuid) else {
            return String::new();
        };
        let Ok(pos) = Player::new(u).position() else {
            return String::new();
        };
        let key_str = normalize_key_id(entity_type);
        let Ok(kind) = Key::of(&key_str) else {
            return String::new();
        };
        let eye_offset = if self.player_is_sneaking(uuid) {
            1.27
        } else {
            1.62
        };
        let (dx, dy, dz) = facing_unit_vector(f64::from(pos.yaw), f64::from(pos.pitch));
        let spawn_pos = Vec3 {
            x: pos.pos.x + dx * 0.6,
            y: pos.pos.y + eye_offset + dy * 0.6,
            z: pos.pos.z + dz * 0.6,
        };
        let vel = Vec3 {
            x: dx * speed,
            y: dy * speed,
            z: dz * speed,
        };
        let yaw = pos.yaw;
        let pitch = pos.pitch;
        let world_handle = pos.world;
        let _ = scheduler::run_on(Owner::World(world_handle), 0, move |ctx| {
            if let Ok(ent_uuid) = ctx.world(world_handle).spawn(kind, spawn_pos, yaw, pitch, "") {
                let _ = ctx.entity(ent_uuid).set_velocity(vel);
            }
            Ok(())
        });
        String::new()
    }

    fn entity_set_velocity(&self, entity_uuid: &str, vx: f64, vy: f64, vz: f64) {
        self.set_velocity(entity_uuid, vx, vy, vz);
    }

    fn entity_teleport(&self, entity_uuid: &str, world: &str, x: f64, y: f64, z: f64) {
        let Some(u) = parse_uuid(entity_uuid) else {
            return;
        };
        let Ok(w) = World::find(world) else {
            return;
        };
        let loc = Location {
            world: w.0,
            pos: Vec3 { x, y, z },
            yaw: 0.0,
            pitch: 0.0,
        };
        with_entity_ctx(u, move |ctx, id| {
            let _ = ctx.entity(id).teleport(&loc);
        });
    }

    fn entity_remove(&self, entity_uuid: &str) {
        if let Some(u) = parse_uuid(entity_uuid) {
            with_entity_ctx(u, move |ctx, id| {
                let _ = ctx.entity(id).remove();
            });
        }
    }

    // --- Raycast ---
    fn target_block(&self, uuid: &str, max_dist: f64) -> Option<TargetBlockSnapshot> {
        let pos = self.player_pos(uuid)?;
        let eye_offset = if self.player_is_sneaking(uuid) {
            1.27
        } else {
            1.62
        };
        let (dx, dy, dz) = facing_unit_vector(pos.yaw, pos.pitch);
        let limit = max_dist.clamp(0.5, 128.0);
        let step = 0.25;
        let mut t = 0.25;
        while t <= limit {
            let bx = (pos.x + dx * t).floor() as i64;
            let by = (pos.y + eye_offset + dy * t).floor() as i64;
            let bz = (pos.z + dz * t).floor() as i64;
            let block = self.get_block(&pos.world, bx, by, bz);
            if !block.is_empty() && block != "minecraft:air" && block != "air" {
                return Some(TargetBlockSnapshot {
                    world: pos.world,
                    x: bx,
                    y: by,
                    z: bz,
                    block,
                });
            }
            t += step;
        }
        None
    }

    fn eco_balance(&self, uuid: &str) -> f64 {
        parse_uuid(uuid)
            .and_then(|u| Economy::balance(u, "").ok())
            .unwrap_or(0.0)
    }

    fn eco_withdraw(&self, uuid: &str, amount: f64) -> bool {
        if amount <= 0.0 || !amount.is_finite() {
            return false;
        }
        parse_uuid(uuid)
            .and_then(|u| Economy::withdraw(u, "", amount).ok())
            .is_some_and(|out| out.is_done())
    }

    fn eco_deposit(&self, uuid: &str, amount: f64) -> bool {
        if amount <= 0.0 || !amount.is_finite() {
            return false;
        }
        parse_uuid(uuid)
            .and_then(|u| Economy::deposit(u, "", amount).ok())
            .is_some_and(|out| out.is_done())
    }

    fn log_info(&self, msg: &str) {
        soulshale_plugin::info!("scriptcore: {msg}");
    }

    fn log_warn(&self, msg: &str) {
        soulshale_plugin::warn!("scriptcore: {msg}");
    }
}

const MAX_BLOCK_CACHE_ENTRIES: usize = 8192;

/// Explicit per-script capability flags loaded from header directives
/// (`// @allow console`, `// @allow player_cmd`, `// @allow file_write`, `// @allow economy`,
/// `// @allow world_edit`, or `// @allow all`). Default-deny for high-privilege APIs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptCapabilities {
    /// Allows `run_console`.
    pub console: bool,
    /// Allows `run_player`.
    pub player_cmd: bool,
    /// Allows `write_text_file` and `save_yaml_file`.
    pub file_write: bool,
    /// Allows `eco_withdraw` and `eco_deposit`.
    pub economy: bool,
    /// Allows `set_block`.
    pub world_edit: bool,
    /// Allows outbound `http_post_json` webhooks.
    pub network: bool,
}

impl ScriptCapabilities {
    /// Parses `// @allow <cap>` directives from the script source header (lines starting with `//`).
    pub fn from_source(source: &str) -> Self {
        let mut caps = Self::default();
        for line in source.lines().take(64) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some(comment) = trimmed.strip_prefix("//") else {
                break;
            };
            if let Some(rest) = comment.trim().strip_prefix("@allow") {
                for tok in rest.split(|c: char| c.is_whitespace() || c == ',') {
                    match tok.trim().to_ascii_lowercase().as_str() {
                        "all" => {
                            caps = Self {
                                console: true,
                                player_cmd: true,
                                file_write: true,
                                economy: true,
                                world_edit: true,
                                network: true,
                            };
                        }
                        "console" => caps.console = true,
                        "player_cmd" | "player" => caps.player_cmd = true,
                        "file_write" | "files" => caps.file_write = true,
                        "economy" | "eco" => caps.economy = true,
                        "world_edit" | "blocks" => caps.world_edit = true,
                        "network" | "http" | "webhook" => caps.network = true,
                        _ => {}
                    }
                }
            }
        }
        caps
    }
}

/// Captures event, command, and timer registrations during a script's top-level init run.
#[derive(Clone, Debug, Default)]
pub struct ScriptRegistrations {
    /// Registered event handlers: `(event_name, fn_name)`.
    pub events: Vec<(String, String)>,
    /// Registered commands: `(cmd_name, perm, fn_name)`.
    pub commands: Vec<(String, String, String)>,
    /// Registered periodic timers: `(period_ticks, fn_name)`.
    pub timers: Vec<(u64, String)>,
}

/// Builds a sandboxed [`rhai::Engine`] with all `scriptcore` host functions registered.
pub fn build_engine(
    host: Arc<dyn HostBridge>,
    vars: Arc<VarStore>,
    data_dir: PathBuf,
    regs: Arc<Mutex<ScriptRegistrations>>,
) -> Engine {
    build_engine_with_caps(host, vars, data_dir, regs, ScriptCapabilities::default())
}

/// Builds a sandboxed [`rhai::Engine`] with explicit per-script capability gates.
pub fn build_engine_with_caps(
    host: Arc<dyn HostBridge>,
    vars: Arc<VarStore>,
    data_dir: PathBuf,
    regs: Arc<Mutex<ScriptRegistrations>>,
    caps: ScriptCapabilities,
) -> Engine {
    let mut engine = Engine::new();
    engine.set_max_operations(250_000);
    engine.set_max_expr_depths(64, 32);
    engine.set_max_call_levels(32);
    engine.set_max_string_size(64 * 1024);
    engine.set_max_array_size(4096);
    engine.set_max_map_size(2048);

    // --- Registration API ---
    {
        let r = Arc::clone(&regs);
        engine.register_fn("on_event", move |event_name: &str, fn_name: &str| {
            r.lock()
                .events
                .push((event_name.trim().to_ascii_lowercase(), fn_name.trim().to_owned()));
        });
    }
    {
        let r = Arc::clone(&regs);
        engine.register_fn(
            "register_command",
            move |cmd_name: &str, perm: &str, fn_name: &str| {
                r.lock().commands.push((
                    cmd_name.trim().trim_start_matches('/').to_ascii_lowercase(),
                    perm.trim().to_owned(),
                    fn_name.trim().to_owned(),
                ));
            },
        );
    }
    {
        let r = Arc::clone(&regs);
        engine.register_fn("every_ticks", move |ticks: i64, fn_name: &str| {
            let period = u64::try_from(ticks.max(1)).unwrap_or(1);
            r.lock().timers.push((period, fn_name.trim().to_owned()));
        });
    }

    // --- Messaging & Feedback ---
    {
        let h = Arc::clone(&host);
        engine.register_fn("send_msg", move |uuid: &str, text: &str| {
            h.send_msg(uuid, text);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("send_actionbar", move |uuid: &str, text: &str| {
            h.send_actionbar(uuid, text);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("send_title", move |uuid: &str, title: &str, sub: &str| {
            h.send_title(uuid, title, sub);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("broadcast", move |text: &str| {
            h.broadcast(text);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "play_sound",
            move |uuid: &str, sound: &str, vol: f64, pitch: f64| {
                h.play_sound(uuid, sound, vol, pitch);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "spawn_particle",
            move |world: &str, x: f64, y: f64, z: f64, particle: &str, count: i64| {
                h.spawn_particle(world, x, y, z, particle, count);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "spawn_particle_ext",
            move |world: &str,
                  x: f64,
                  y: f64,
                  z: f64,
                  particle: &str,
                  count: i64,
                  dx: f64,
                  dy: f64,
                  dz: f64,
                  speed: f64| {
                h.spawn_particle_ext(world, x, y, z, particle, count, dx, dy, dz, speed);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "spawn_dust_particle",
            move |world: &str,
                  x: f64,
                  y: f64,
                  z: f64,
                  r: i64,
                  g: i64,
                  b: i64,
                  size: f64,
                  count: i64,
                  dx: f64,
                  dy: f64,
                  dz: f64| {
                h.spawn_dust_particle(world, x, y, z, r, g, b, size, count, dx, dy, dz);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "player_spawn_particle",
            move |uuid: &str,
                  x: f64,
                  y: f64,
                  z: f64,
                  particle: &str,
                  count: i64,
                  dx: f64,
                  dy: f64,
                  dz: f64,
                  speed: f64| {
                h.player_spawn_particle(uuid, x, y, z, particle, count, dx, dy, dz, speed);
            },
        );
    }

    // --- Players & World ---
    {
        let h = Arc::clone(&host);
        engine.register_fn("online_players", move || -> rhai::Array {
            h.online_players().into_iter().map(Dynamic::from).collect()
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_name", move |uuid: &str| -> String {
            h.player_name(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_pos", move |uuid: &str| -> Dynamic {
            h.player_pos(uuid)
                .map_or(Dynamic::UNIT, |p| p.to_dynamic())
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_world", move |uuid: &str| -> String {
            h.player_world(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_has_perm", move |uuid: &str, perm: &str| -> bool {
            h.player_has_perm(uuid, perm)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_is_sneaking", move |uuid: &str| -> bool {
            h.player_is_sneaking(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_is_op", move |uuid: &str| -> bool {
            h.player_is_op(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("is_gliding", move |uuid: &str| -> bool {
            h.player_is_gliding(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("is_on_ground", move |uuid: &str| -> bool {
            h.player_is_on_ground(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("is_flying", move |uuid: &str| -> bool {
            h.player_is_flying(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("allow_flight", move |uuid: &str| -> bool {
            h.player_allow_flight(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_allow_flight", move |uuid: &str, allow: bool| {
            h.set_allow_flight(uuid, allow);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_flying", move |uuid: &str, flying: bool| {
            h.set_flying(uuid, flying);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_freeze_ticks", move |uuid: &str, ticks: i64| {
            h.set_freeze_ticks(uuid, ticks);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("fish_hook", move |uuid: &str| -> String {
            h.fish_hook(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_item_lore", move |uuid: &str, lore: &str| {
            h.set_item_lore(uuid, lore);
        });
    }
    {
        let h = Arc::clone(&host);
        let allowed = caps.network;
        engine.register_fn("http_post_json", move |url: &str, body: &str| -> bool {
            if !allowed {
                h.log_warn("scriptcore denied http_post_json (add '// @allow network' header to opt in)");
                return false;
            }
            h.http_post_json(url, body)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("held_item", move |uuid: &str| -> Dynamic {
            h.held_item(uuid)
                .map_or(Dynamic::UNIT, |item| item.to_dynamic())
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("offhand_item", move |uuid: &str| -> Dynamic {
            h.offhand_item(uuid)
                .map_or(Dynamic::UNIT, |item| item.to_dynamic())
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_armor", move |uuid: &str| -> Dynamic {
            h.player_armor(uuid).to_dynamic()
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_health", move |uuid: &str| -> f64 {
            h.player_health(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_max_health", move |uuid: &str| -> f64 {
            h.player_max_health(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_health", move |uuid: &str, hp: f64| {
            h.set_health(uuid, hp);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_food", move |uuid: &str| -> i64 {
            h.player_food(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_food", move |uuid: &str, food: i64| {
            h.set_food(uuid, food);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_gamemode", move |uuid: &str| -> String {
            h.player_gamemode(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("extinguish", move |uuid: &str| {
            h.extinguish(uuid);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("set_fire_ticks", move |uuid: &str, ticks: i64| {
            h.set_fire_ticks(uuid, ticks);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("held_item_pdc", move |uuid: &str, key: &str| -> String {
            h.held_item(uuid)
                .and_then(|item| {
                    item.pdc.get(key).cloned().or_else(|| {
                        let suffix = format!(":{key}");
                        item.pdc
                            .iter()
                            .find(|(k, _)| k.ends_with(&suffix))
                            .map(|(_, v)| v.clone())
                    })
                })
                .unwrap_or_default()
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "set_held_pdc",
            move |uuid: &str, key: &str, val: &str| {
                h.set_held_pdc(uuid, key, val);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("held_custom_model_data", move |uuid: &str| -> i64 {
            h.held_item(uuid).map_or(0, |i| i.custom_model_data)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("item_nbt_snbt", move |uuid: &str| -> String {
            h.held_item(uuid).map_or_else(String::new, |i| i.snbt)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("give_item_ext", move |uuid: &str, item_map: Map| {
            h.give_item_ext(uuid, ItemSpec::from_map(&item_map));
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("damage_entity", move |entity_uuid: &str, amount: f64| {
            h.damage_entity(entity_uuid, amount);
        });
    }
    // --- Chest GUI (`skript-gui` replacement) ---
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "open_gui",
            move |uuid: &str, title: &str, rows: i64, items: rhai::Array, click_fn: &str| {
                let specs: Vec<ItemSpec> = items
                    .into_iter()
                    .filter_map(|d| d.try_cast::<Map>().map(|m| ItemSpec::from_map(&m)))
                    .collect();
                h.open_gui(uuid, title, rows, specs, click_fn);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("close_gui", move |uuid: &str| {
            h.close_gui(uuid);
        });
    }
    // --- Entities & Projectiles ---
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "entities_near",
            move |world: &str, x: f64, y: f64, z: f64, radius: f64| -> rhai::Array {
                h.entities_near(world, x, y, z, radius)
                    .into_iter()
                    .map(|e| e.to_dynamic())
                    .collect()
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "spawn_entity",
            move |world: &str,
                  x: f64,
                  y: f64,
                  z: f64,
                  entity_type: &str,
                  name: &str,
                  health: f64|
                  -> String {
                h.spawn_entity(world, x, y, z, entity_type, name, health)
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "launch_projectile",
            move |uuid: &str, entity_type: &str, speed: f64| -> String {
                h.launch_projectile(uuid, entity_type, speed)
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "entity_set_velocity",
            move |entity_uuid: &str, vx: f64, vy: f64, vz: f64| {
                h.entity_set_velocity(entity_uuid, vx, vy, vz);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "entity_teleport",
            move |entity_uuid: &str, world: &str, x: f64, y: f64, z: f64| {
                h.entity_teleport(entity_uuid, world, x, y, z);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("entity_remove", move |entity_uuid: &str| {
            h.entity_remove(entity_uuid);
        });
    }
    // --- Raycast & Look Direction ---
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_facing", move |uuid: &str| -> Dynamic {
            let Some(pos) = h.player_pos(uuid) else {
                return Dynamic::UNIT;
            };
            let (x, y, z) = facing_unit_vector(pos.yaw, pos.pitch);
            let mut map = Map::new();
            map.insert("x".into(), Dynamic::from(x));
            map.insert("y".into(), Dynamic::from(y));
            map.insert("z".into(), Dynamic::from(z));
            map.insert("yaw".into(), Dynamic::from(pos.yaw));
            map.insert("pitch".into(), Dynamic::from(pos.pitch));
            Dynamic::from_map(map)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("player_eye_pos", move |uuid: &str| -> Dynamic {
            let Some(pos) = h.player_pos(uuid) else {
                return Dynamic::UNIT;
            };
            let eye_offset = if h.player_is_sneaking(uuid) {
                1.27
            } else {
                1.62
            };
            let mut map = Map::new();
            map.insert("world".into(), Dynamic::from(pos.world));
            map.insert("x".into(), Dynamic::from(pos.x));
            map.insert("y".into(), Dynamic::from(pos.y + eye_offset));
            map.insert("z".into(), Dynamic::from(pos.z));
            map.insert("yaw".into(), Dynamic::from(pos.yaw));
            map.insert("pitch".into(), Dynamic::from(pos.pitch));
            Dynamic::from_map(map)
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "target_block",
            move |uuid: &str, max_dist: f64| -> Dynamic {
                h.target_block(uuid, max_dist)
                    .map_or(Dynamic::UNIT, |b| b.to_dynamic())
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "set_velocity",
            move |uuid: &str, vx: f64, vy: f64, vz: f64| {
                h.set_velocity(uuid, vx, vy, vz);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "teleport",
            move |uuid: &str, world: &str, x: f64, y: f64, z: f64| {
                h.teleport(uuid, world, x, y, z);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("heal", move |uuid: &str, amount: f64| {
            h.heal(uuid, amount);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("damage", move |uuid: &str, amount: f64| {
            h.damage(uuid, amount);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "give_item",
            move |uuid: &str, id: &str, amount: i64, name: &str, lore: &str| {
                h.give_item(uuid, id, amount, name, lore);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("remove_held", move |uuid: &str, amount: i64| {
            h.remove_held(uuid, amount);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "set_block",
            move |world: &str, x: i64, y: i64, z: i64, block: &str| {
                h.set_block(world, x, y, z, block);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "get_block",
            move |world: &str, x: i64, y: i64, z: i64| -> String {
                h.get_block(world, x, y, z)
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn(
            "give_effect",
            move |uuid: &str, effect: &str, secs: i64, amp: i64| {
                h.give_effect(uuid, effect, secs, amp);
            },
        );
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("kick", move |uuid: &str, reason: &str| {
            h.kick(uuid, reason);
        });
    }
    {
        let h = Arc::clone(&host);
        let allowed = caps.console;
        engine.register_fn("run_console", move |cmd: &str| {
            if !allowed {
                h.log_warn("scriptcore denied run_console (add '// @allow console' header to opt in)");
                return;
            }
            if cmd.chars().any(|c| c.is_control() || c == '\0') {
                h.log_warn("scriptcore rejected run_console command containing control chars");
                return;
            }
            h.run_console(cmd);
        });
    }
    {
        let h = Arc::clone(&host);
        let allowed = caps.player_cmd;
        engine.register_fn("run_player", move |uuid: &str, cmd: &str| {
            if !allowed {
                h.log_warn("scriptcore denied run_player (add '// @allow player_cmd' header to opt in)");
                return;
            }
            if cmd.chars().any(|c| c.is_control() || c == '\0') {
                h.log_warn("scriptcore rejected run_player command containing control chars");
                return;
            }
            h.run_player(uuid, cmd);
        });
    }

    // --- Economy ---
    {
        let h = Arc::clone(&host);
        engine.register_fn("eco_balance", move |uuid: &str| -> f64 {
            h.eco_balance(uuid)
        });
    }
    {
        let h = Arc::clone(&host);
        let allowed = caps.economy;
        engine.register_fn("eco_withdraw", move |uuid: &str, amount: f64| -> bool {
            if !allowed {
                h.log_warn("scriptcore denied eco_withdraw (add '// @allow economy' header to opt in)");
                return false;
            }
            if amount <= 0.0 || !amount.is_finite() {
                return false;
            }
            h.eco_withdraw(uuid, amount)
        });
    }
    {
        let h = Arc::clone(&host);
        let allowed = caps.economy;
        engine.register_fn("eco_deposit", move |uuid: &str, amount: f64| -> bool {
            if !allowed {
                h.log_warn("scriptcore denied eco_deposit (add '// @allow economy' header to opt in)");
                return false;
            }
            if amount <= 0.0 || !amount.is_finite() {
                return false;
            }
            h.eco_deposit(uuid, amount)
        });
    }

    // --- Persistent Storage (SQLite WAL) ---
    {
        let v = Arc::clone(&vars);
        engine.register_fn("var_get", move |key: &str| -> Dynamic {
            v.get(key).map_or(Dynamic::UNIT, Dynamic::from)
        });
    }
    {
        let v = Arc::clone(&vars);
        let h = Arc::clone(&host);
        engine.register_fn("var_set", move |key: &str, val: Dynamic| {
            if let Err(e) = v.set(key, &val.to_string()) {
                h.log_warn(&format!("var_set error: {e}"));
            }
        });
    }
    {
        let v = Arc::clone(&vars);
        engine.register_fn("var_del", move |key: &str| -> bool { v.delete(key) });
    }
    {
        let v = Arc::clone(&vars);
        engine.register_fn("var_exists", move |key: &str| -> bool { v.exists(key) });
    }
    {
        let v = Arc::clone(&vars);
        engine.register_fn("var_list", move |prefix: &str| -> rhai::Array {
            v.keys_with_prefix(prefix)
                .into_iter()
                .map(Dynamic::from)
                .collect()
        });
    }

    // --- Sandboxed Files ---
    {
        let dir = data_dir.clone();
        engine.register_fn(
            "read_text_file",
            move |rel_path: &str| -> Result<String, Box<rhai::EvalAltResult>> {
                read_sandboxed_file(&dir, rel_path).map_err(|e| e.into())
            },
        );
    }
    {
        let dir = data_dir.clone();
        let allowed = caps.file_write;
        engine.register_fn(
            "write_text_file",
            move |rel_path: &str, content: &str| -> Result<(), Box<rhai::EvalAltResult>> {
                if !allowed {
                    return Err("write_text_file denied (add '// @allow file_write' header to opt in)".into());
                }
                write_sandboxed_file(&dir, rel_path, content).map_err(|e| e.into())
            },
        );
    }

    // --- Built-in JSON & YAML (`skript-yaml` replacement) ---
    engine.register_fn(
        "json_parse",
        |text: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            let val: serde_json::Value =
                serde_json::from_str(text).map_err(|e| format!("json_parse error: {e}"))?;
            json_to_dynamic(&val).map_err(|e| e.into())
        },
    );
    engine.register_fn(
        "json_stringify",
        |val: Dynamic| -> Result<String, Box<rhai::EvalAltResult>> {
            let json = dynamic_to_json(&val)?;
            serde_json::to_string(&json).map_err(|e| format!("json_stringify error: {e}").into())
        },
    );
    engine.register_fn(
        "yaml_parse",
        |text: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
            let val: serde_yaml::Value =
                serde_yaml::from_str(text).map_err(|e| format!("yaml_parse error: {e}"))?;
            yaml_to_dynamic(&val).map_err(|e| e.into())
        },
    );
    engine.register_fn(
        "yaml_stringify",
        |val: Dynamic| -> Result<String, Box<rhai::EvalAltResult>> {
            let yaml = dynamic_to_yaml(&val)?;
            serde_yaml::to_string(&yaml).map_err(|e| format!("yaml_stringify error: {e}").into())
        },
    );
    {
        let dir = data_dir.clone();
        engine.register_fn(
            "load_yaml_file",
            move |rel_path: &str| -> Result<Dynamic, Box<rhai::EvalAltResult>> {
                let text = read_sandboxed_file(&dir, rel_path)?;
                let val: serde_yaml::Value =
                    serde_yaml::from_str(&text).map_err(|e| format!("yaml_parse error: {e}"))?;
                yaml_to_dynamic(&val).map_err(|e| e.into())
            },
        );
    }
    {
        let dir = data_dir;
        let allowed = caps.file_write;
        engine.register_fn(
            "save_yaml_file",
            move |rel_path: &str, val: Dynamic| -> Result<(), Box<rhai::EvalAltResult>> {
                if !allowed {
                    return Err("save_yaml_file denied (add '// @allow file_write' header to opt in)".into());
                }
                let yaml = dynamic_to_yaml(&val)?;
                let text = serde_yaml::to_string(&yaml)
                    .map_err(|e| format!("yaml_stringify error: {e}"))?;
                write_sandboxed_file(&dir, rel_path, &text).map_err(|e| e.into())
            },
        );
    }

    // --- Utility ---
    engine.register_fn("now_ms", now_unix_ms);
    engine.register_fn("rand_range", |min: i64, max: i64| -> i64 {
        if min >= max {
            return min;
        }
        rand::rng().random_range(min..=max)
    });
    engine.register_fn("color", |text: &str| -> String { translate_color(text) });
    engine.register_fn("strip_color", |text: &str| -> String { strip_color(text) });
    {
        let h = Arc::clone(&host);
        engine.register_fn("log_info", move |msg: &str| {
            h.log_info(msg);
        });
    }
    {
        let h = Arc::clone(&host);
        engine.register_fn("log_warn", move |msg: &str| {
            h.log_warn(msg);
        });
    }

    // Ergonomic string conversions (`"42".to_int()`, `"3.5".to_float()`).
    engine.register_fn("to_int", |s: &str| -> i64 {
        s.trim()
            .parse::<i64>()
            .or_else(|_| s.trim().parse::<f64>().map(|f| f as i64))
            .unwrap_or(0)
    });
    engine.register_fn("to_float", |s: &str| -> f64 {
        s.trim().parse::<f64>().unwrap_or(0.0)
    });

    engine
}

/// Helper to build a Rhai `Map` from key-value pairs for event payloads.
pub fn event_map(pairs: impl IntoIterator<Item = (&'static str, Dynamic)>) -> Dynamic {
    let mut map = Map::new();
    for (k, v) in pairs {
        map.insert(k.into(), v);
    }
    Dynamic::from_map(map)
}

/// Helper to evaluate a compiled AST top-level in a fresh scope to trigger registrations.
pub fn run_ast_init(engine: &Engine, ast: &rhai::AST) -> Result<(), String> {
    let mut scope = Scope::new();
    engine
        .run_ast_with_scope(&mut scope, ast)
        .map_err(|e| format!("{e}"))
}

/// Default empty map placeholder for scripts expecting `event`.
pub fn empty_event_map() -> Map {
    Map::new()
}
