//! Direct BackpackPlus `config.yml` and `localization/*.yml` loader.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_yaml::Value;

use crate::error::BackpackResult;
use crate::text::{file_sha1_hex, normalize_item_id};

/// Backpack tier behavior mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackpackType {
    /// Any non-blacklisted item may be placed in the backpack.
    #[default]
    Default,
    /// Only items listed in `allowed_items` may be placed in the backpack.
    Filtered,
}

impl BackpackType {
    /// Parses `DEFAULT` or `FILTERED` (case-insensitive).
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("FILTERED") {
            Self::Filtered
        } else {
            Self::Default
        }
    }

    /// Returns the canonical uppercase label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "DEFAULT",
            Self::Filtered => "FILTERED",
        }
    }
}

/// Crafting recipe specification for a backpack tier.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CraftingRecipe {
    /// 3-row recipe pattern (e.g., `["123", "456", "789"]`).
    pub pattern: Vec<String>,
    /// Key-to-material mapping.
    pub ingredients: BTreeMap<String, String>,
}

/// Configuration for a single backpack tier from `backpack-tiers`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackpackTierConfig {
    /// Numeric tier ID (e.g., 1, 2, 3, 4).
    pub id: i32,
    /// Item display name (MiniMessage / hex / legacy).
    pub display_name: String,
    /// Optional custom GUI title (empty falls back to `display_name`).
    pub gui_title: String,
    /// Optional base64 player skull texture hash.
    pub skull_hash: String,
    /// Permission node required to craft this tier.
    pub permission_craft: String,
    /// Permission node required to use this tier.
    pub permission_use: String,
    /// Tier mode (`DEFAULT` or `FILTERED`).
    pub kind: BackpackType,
    /// Whether this tier can be crafted.
    pub can_be_crafted: bool,
    /// Whether this tier renders as a player skull instead of `material`.
    pub is_skull: bool,
    /// Resource-pack custom model ID.
    pub custom_model_id: i32,
    /// Configured storage capacity (slots).
    pub size: usize,
    /// Item material ID (e.g., `minecraft:brown_dye`).
    pub material: String,
    /// Optional crafting recipe.
    pub crafting: Option<CraftingRecipe>,
    /// Whether only the owning player may open the backpack.
    pub owner_only: bool,
    /// Allowed item IDs when `kind == BackpackType::Filtered`.
    pub allowed_items: HashSet<String>,
    /// Optional extra lore description lines.
    pub description: Vec<String>,
    /// Whether backpack contents summary is shown in item lore.
    pub show_content: bool,
}

impl BackpackTierConfig {
    /// Returns the chest inventory size (9, 18, 27, 36, 45, or 54) for a single GUI page.
    /// Tiers larger than 54 paginate across multiple pages with 45 content slots per page.
    #[must_use]
    pub fn chest_page_size(&self) -> usize {
        if self.size > 54 {
            54
        } else {
            let rounded = self.size.clamp(9, 54).div_ceil(9) * 9;
            rounded.clamp(9, 54)
        }
    }

    /// Number of usable content slots per page.
    #[must_use]
    pub fn content_slots_per_page(&self) -> usize {
        if self.size > 54 {
            45
        } else {
            self.chest_page_size()
        }
    }

    /// Total number of pages required to display all `self.size` slots.
    #[must_use]
    pub fn max_pages(&self) -> usize {
        let per_page = self.content_slots_per_page();
        self.size.max(1).div_ceil(per_page)
    }

    /// Returns `true` if `item_id` is allowed inside this tier (ignoring global blocklist).
    #[must_use]
    pub fn allows_item(&self, item_id: &str) -> bool {
        if self.kind == BackpackType::Default {
            return true;
        }
        let norm = normalize_item_id(item_id);
        self.allowed_items.contains(&norm)
    }
}

/// Complete BackpackPlus configuration + localization + resource-pack metadata bundle.
#[derive(Clone, Debug)]
pub struct LoadedBundle {
    /// Resolved directory containing `config.yml` and `localization/`.
    pub config_dir: PathBuf,
    /// Resolved SQLite database path (`backpack.db`).
    pub db_path: PathBuf,
    /// Active localization code (e.g., `"eng"`).
    pub language: String,
    /// Debug logging flag.
    pub debug: bool,
    /// Open cooldown in milliseconds.
    pub backpack_cooldown_ms: u64,
    /// Whether bundles may be placed inside backpacks.
    pub allow_bundles_in_backpacks: bool,
    /// Whether backpacks are kept in inventory after death.
    pub keep_backpacks_after_death: bool,
    /// Permission node required to keep backpacks after death.
    pub keep_backpacks_after_death_permission: String,
    /// Whether per-tier use permissions are enforced.
    pub permissions_to_use_backpack: bool,
    /// Whether inserting backpacks into other containers is blocked.
    pub block_backpack_insert_containers: bool,
    /// Whether skulls are used instead of resource-pack custom models.
    pub use_skulls_backpack: bool,
    /// Whether player resource pack is enabled.
    pub use_resource_pack: bool,
    /// Configured resource-pack download URL.
    pub resource_pack_url: String,
    /// Configured resource-pack SHA-1 hash from `config.yml`.
    pub resource_pack_hash: String,
    /// Computed SHA-1 hex digest of local `pack/resourcepack.zip` if present.
    pub local_resource_pack_sha1: Option<String>,
    /// Local `pack/resourcepack.zip` byte length if present.
    pub local_resource_pack_bytes: Option<u64>,
    /// Globally blocked material IDs (normalized to `minecraft:<lower>`).
    pub blocked_materials: HashSet<String>,
    /// Globally blocked custom item names.
    pub blocked_items: HashSet<String>,
    /// Container types blocked from receiving backpacks.
    pub blocked_containers: HashSet<String>,
    /// Interactive blocks that take priority over opening a held backpack.
    pub blocked_interaction_blocks: HashSet<String>,
    /// Configured backpack tiers keyed by numeric tier ID.
    pub tiers: BTreeMap<i32, BackpackTierConfig>,
    /// Loaded localization messages (`localization/<lang>.yml`).
    pub messages: HashMap<String, String>,
    /// Non-fatal warnings collected during loading.
    pub warnings: Vec<String>,
}

impl LoadedBundle {
    /// Resolves config directory: prefers sibling `../BackpackPlus` if it contains `config.yml`,
    /// otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("BackpackPlus");
            if sibling.join("config.yml").is_file() || sibling.join("backpack.db").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `localization/<lang>.yml`, and optional `pack/resourcepack.zip` metadata.
    pub fn load_from_dir(config_dir: &Path) -> BackpackResult<Self> {
        let mut warnings = Vec::new();
        let config_path = config_dir.join("config.yml");
        let root: Value = if config_path.is_file() {
            let raw = std::fs::read_to_string(&config_path)?;
            serde_yaml::from_str(&raw)?
        } else {
            warnings.push(format!("config.yml not found in {}", config_dir.display()));
            Value::Null
        };

        let language = get_str(&root, "language").unwrap_or("eng").to_owned();
        let debug = get_bool(&root, "debug").unwrap_or(false);
        let backpack_cooldown_ms = get_u64(&root, "backpack-cooldown").unwrap_or(2000);
        let allow_bundles_in_backpacks =
            get_bool(&root, "allow-bundles-in-backpacks").unwrap_or(false);
        let keep_backpacks_after_death =
            get_bool(&root, "keep-backpacks-after-death").unwrap_or(false);
        let keep_backpacks_after_death_permission =
            get_str(&root, "keep-backpacks-after-death-permission")
                .unwrap_or("backpackplus.keep.backpacks")
                .to_owned();
        let permissions_to_use_backpack =
            get_bool(&root, "permissions-to-use-backpack").unwrap_or(false);
        let block_backpack_insert_containers =
            get_bool(&root, "block-backpack-insert-containers").unwrap_or(false);
        let use_skulls_backpack = get_bool(&root, "use-skulls-backpack").unwrap_or(false);
        let use_resource_pack = get_bool(&root, "use-resource-pack").unwrap_or(false);
        let resource_pack_url = get_str(&root, "resource-pack-url").unwrap_or("").to_owned();
        let resource_pack_hash = get_str(&root, "resource-pack-hash").unwrap_or("").to_owned();

        let blocked_materials = get_string_list(&root, "blocked-materials")
            .into_iter()
            .map(|s| normalize_item_id(&s))
            .collect();
        let blocked_items = get_string_list(&root, "blocked-items")
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let blocked_containers = get_string_list(&root, "blocked-containers")
            .into_iter()
            .map(|s| s.to_ascii_uppercase())
            .collect();
        let blocked_interaction_blocks = get_string_list(&root, "blocked-backpack-interaction-blocks")
            .into_iter()
            .map(|s| normalize_item_id(&s))
            .collect();

        let mut tiers = BTreeMap::new();
        if let Some(Value::Mapping(map)) = root.get("backpack-tiers") {
            for (k, v) in map {
                let Some(tier_id) = value_to_i32(k) else {
                    warnings.push(format!("ignoring non-numeric tier key: {k:?}"));
                    continue;
                };
                tiers.insert(tier_id, parse_tier(tier_id, v));
            }
        }
        if tiers.is_empty() {
            warnings.push("no backpack-tiers found in config.yml; loading built-in defaults".to_owned());
            tiers = default_tiers();
        }

        let loc_path = config_dir.join("localization").join(format!("{language}.yml"));
        let messages = if loc_path.is_file() {
            load_localization(&loc_path).unwrap_or_else(|e| {
                warnings.push(format!("failed to load {}: {e}", loc_path.display()));
                HashMap::new()
            })
        } else {
            let fallback = config_dir.join("localization").join("eng.yml");
            if fallback.is_file() {
                warnings.push(format!(
                    "localization {language}.yml missing; falling back to eng.yml"
                ));
                load_localization(&fallback).unwrap_or_default()
            } else {
                HashMap::new()
            }
        };

        let pack_path = config_dir.join("pack").join("resourcepack.zip");
        let (local_resource_pack_sha1, local_resource_pack_bytes) = if pack_path.is_file() {
            let bytes_len = std::fs::metadata(&pack_path).ok().map(|m| m.len());
            (file_sha1_hex(&pack_path), bytes_len)
        } else {
            (None, None)
        };

        let db_path = config_dir.join("backpack.db");

        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            db_path,
            language,
            debug,
            backpack_cooldown_ms,
            allow_bundles_in_backpacks,
            keep_backpacks_after_death,
            keep_backpacks_after_death_permission,
            permissions_to_use_backpack,
            block_backpack_insert_containers,
            use_skulls_backpack,
            use_resource_pack,
            resource_pack_url,
            resource_pack_hash,
            local_resource_pack_sha1,
            local_resource_pack_bytes,
            blocked_materials,
            blocked_items,
            blocked_containers,
            blocked_interaction_blocks,
            tiers,
            messages,
            warnings,
        })
    }

    /// Looks up a tier by ID.
    #[must_use]
    pub fn tier(&self, id: i32) -> Option<&BackpackTierConfig> {
        self.tiers.get(&id)
    }

    /// Looks up a localization message or returns `fallback`.
    #[must_use]
    pub fn msg<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.messages.get(key).map_or(fallback, String::as_str)
    }

    /// Returns `true` if `item_id` is blocked globally (or is a bundle when disallowed).
    #[must_use]
    pub fn is_item_blocked(&self, item_id: &str) -> bool {
        let norm = normalize_item_id(item_id);
        if self.blocked_materials.contains(&norm) {
            return true;
        }
        if !self.allow_bundles_in_backpacks && norm.ends_with("bundle") {
            return true;
        }
        false
    }
}

fn parse_tier(id: i32, v: &Value) -> BackpackTierConfig {
    let display_name = get_str(v, "displayName")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("<gold>Backpack Tier {id}"));
    let gui_title = get_str(v, "gui-title").unwrap_or("").to_owned();
    let skull_hash = get_str(v, "backpack-skull-hash").unwrap_or("").to_owned();
    let permission_craft = get_str(v, "permission-craft")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("backpackplus.craft.{id}"));
    let permission_use = get_str(v, "permission-use")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("backpackplus.use.{id}"));
    let kind = get_str(v, "type")
        .map(BackpackType::parse)
        .unwrap_or(BackpackType::Default);
    let can_be_crafted = get_bool(v, "can-be-crafted").unwrap_or(true);
    let is_skull = get_bool(v, "is-skull").unwrap_or(false);
    let custom_model_id = get_i32(v, "custom-model-id").unwrap_or(0);
    let size = get_u64(v, "size").unwrap_or(9).max(9) as usize;
    let material = get_str(v, "material")
        .map(normalize_item_id)
        .unwrap_or_else(|| "minecraft:brown_dye".to_owned());
    let owner_only = get_bool(v, "owner-only").unwrap_or(false);
    let show_content = get_bool(v, "show-content").unwrap_or(true);
    let allowed_items = get_string_list(v, "allowed-items")
        .into_iter()
        .map(|s| normalize_item_id(&s))
        .collect();
    let description = get_string_list(v, "description");
    let crafting = v.get("crafting").and_then(parse_crafting);

    BackpackTierConfig {
        id,
        display_name,
        gui_title,
        skull_hash,
        permission_craft,
        permission_use,
        kind,
        can_be_crafted,
        is_skull,
        custom_model_id,
        size,
        material,
        crafting,
        owner_only,
        allowed_items,
        description,
        show_content,
    }
}

fn parse_crafting(v: &Value) -> Option<CraftingRecipe> {
    let pattern = get_string_list(v, "pattern");
    let mut ingredients = BTreeMap::new();
    if let Some(Value::Mapping(map)) = v.get("ingredient") {
        for (k, val) in map {
            let key = match k {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => continue,
            };
            if let Some(s) = val.as_str() {
                ingredients.insert(key, normalize_item_id(s));
            }
        }
    }
    if pattern.is_empty() && ingredients.is_empty() {
        None
    } else {
        Some(CraftingRecipe {
            pattern,
            ingredients,
        })
    }
}

fn load_localization(path: &Path) -> BackpackResult<HashMap<String, String>> {
    let raw = std::fs::read_to_string(path)?;
    let val: Value = serde_yaml::from_str(&raw)?;
    let mut out = HashMap::new();
    flatten_yaml("", &val, &mut out);
    Ok(out)
}

fn flatten_yaml(prefix: &str, val: &Value, out: &mut HashMap<String, String>) {
    match val {
        Value::Mapping(map) => {
            for (k, v) in map {
                let Some(key_str) = k.as_str() else {
                    continue;
                };
                let next = if prefix.is_empty() {
                    key_str.to_owned()
                } else {
                    format!("{prefix}.{key_str}")
                };
                flatten_yaml(&next, v, out);
            }
        }
        Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}

fn default_tiers() -> BTreeMap<i32, BackpackTierConfig> {
    let mut map = BTreeMap::new();
    for (id, name, size, cmd) in [
        (1, "<#E3680E>Basic Backpack", 9usize, 800_001),
        (2, "<#E0B715>Golden Backpack", 27usize, 800_002),
        (3, "<#00C2C6>Diamond Backpack", 54usize, 800_003),
    ] {
        map.insert(
            id,
            BackpackTierConfig {
                id,
                display_name: name.to_owned(),
                gui_title: String::new(),
                skull_hash: String::new(),
                permission_craft: format!("backpackplus.craft.{id}"),
                permission_use: format!("backpackplus.use.{id}"),
                kind: BackpackType::Default,
                can_be_crafted: true,
                is_skull: false,
                custom_model_id: cmd,
                size,
                material: "minecraft:brown_dye".to_owned(),
                crafting: None,
                owner_only: false,
                allowed_items: HashSet::new(),
                description: Vec::new(),
                show_content: true,
            },
        );
    }
    map
}

fn value_to_i32(v: &Value) -> Option<i32> {
    match v {
        Value::Number(n) => n.as_i64().and_then(|x| i32::try_from(x).ok()),
        Value::String(s) => s.trim().parse::<i32>().ok(),
        _ => None,
    }
}

fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn get_bool(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn get_u64(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn get_i32(v: &Value, key: &str) -> Option<i32> {
    v.get(key).and_then(value_to_i32)
}

fn get_string_list(v: &Value, key: &str) -> Vec<String> {
    let Some(Value::Sequence(seq)) = v.get(key) else {
        return Vec::new();
    };
    seq.iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
