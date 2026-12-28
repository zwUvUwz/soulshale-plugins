//! Data-driven configuration loader for `customfishing` reading `../CustomFishing/`
//! (`contents/item/*.yml`, `contents/competition/*.yml`, `config.yml`) with i18n (`lang/{en,vi}.yml`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Parsed custom fish / loot entry from `CustomFishing/contents/item/*.yml`.
#[derive(Clone, Debug)]
pub struct FishItemDef {
    /// Canonical item ID (e.g. `"clam"`, `"crab"`, `"salmon_gold"`).
    pub id: String,
    /// Vanilla base material (`"minecraft:cod"`, `"minecraft:bread"`, etc.).
    pub material: String,
    /// Display name (legacy `§` codes).
    pub display_name: String,
    /// Extra lore lines (legacy `§` codes).
    pub lore: Vec<String>,
    /// Minimum size (cm).
    pub min_size: f64,
    /// Maximum size (cm).
    pub max_size: f64,
    /// Base sell price.
    pub base_price: f64,
    /// Price bonus per cm above `min_size`.
    pub size_bonus_price: f64,
    /// Show inside `/cfish journal` GUI.
    pub show_in_journal: bool,
    /// Allowed seasons (empty = year-round; reads live season from `nieko`!).
    pub seasons: Vec<String>,
    /// Selection weight.
    pub weight: f64,
    /// Whether the interactive minigame triggers.
    pub minigame_enabled: bool,
    /// Optional `minecraft:item_model` override for custom textures.
    pub item_model: Option<String>,
}

impl FishItemDef {
    /// Computes sell price for a specific caught `size_cm`.
    #[must_use]
    pub fn price_for_size(&self, size_cm: f64) -> f64 {
        let bonus = (size_cm - self.min_size).max(0.0) * self.size_bonus_price;
        ((self.base_price + bonus) * 100.0).round() / 100.0
    }
}

/// Parsed competition template from `CustomFishing/contents/competition/*.yml`.
#[derive(Clone, Debug)]
pub struct CompetitionDef {
    /// Competition key.
    pub id: String,
    /// Goal (`CATCH_AMOUNT`, `TOTAL_SCORE`, `MAX_SIZE`, `TOTAL_SIZE`).
    pub goal: String,
    /// Duration in seconds.
    pub duration_secs: u64,
    /// Minimum online players required for auto-start.
    pub min_players: usize,
}

/// Parsed rod / bait modifier definition from `contents/{rod,bait}/*.yml`.
#[derive(Clone, Debug)]
pub struct GearModifierDef {
    /// Entry ID.
    pub id: String,
    /// Optional `custom-model-data`.
    pub custom_model_data: Option<i32>,
    /// Difficulty offset (`-10`, `+20`, etc.).
    pub difficulty_delta: f64,
    /// Size multiplier (`1.0` default).
    pub size_multiplier: f64,
    /// Wait-time multiplier (`1.0` default).
    pub wait_time_multiplier: f64,
    /// Extra minigame time in seconds (`0.0` default).
    pub game_time_delta_secs: f64,
}

/// Root bundle of `customfishing` configs & translations.
#[derive(Clone, Debug)]
pub struct FishConfigBundle {
    /// Effective root folder (`../CustomFishing/` or `data_dir`).
    pub root_dir: PathBuf,
    /// Active language code (`"vi"` / `"en"`).
    pub language: String,
    /// Loaded fish definitions keyed by ID.
    pub items: BTreeMap<String, FishItemDef>,
    /// Loaded rod modifiers keyed by ID.
    pub rods: BTreeMap<String, GearModifierDef>,
    /// Loaded bait modifiers keyed by ID.
    pub baits: BTreeMap<String, GearModifierDef>,
    /// Loaded competition definitions keyed by ID.
    pub competitions: BTreeMap<String, CompetitionDef>,
    /// Flattened translations (`vi` / `en`).
    pub translations: BTreeMap<String, BTreeMap<String, String>>,
    /// Global minigame toggle.
    pub minigame_enabled: bool,
    /// Competition winner cash reward (deposited via `vaultcore`).
    pub comp_reward_money: f64,
}

const DEFAULT_EN_YML: &str = include_str!("../lang/en.yml");
const DEFAULT_VI_YML: &str = include_str!("../lang/vi.yml");

impl FishConfigBundle {
    /// Resolves `../CustomFishing/` if present, otherwise `data_dir`.
    #[must_use]
    pub fn resolve_root(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("CustomFishing");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads all item/competition definitions and translations.
    #[must_use]
    pub fn load(data_dir: &Path) -> Self {
        let root_dir = Self::resolve_root(data_dir);
        let mut language = "vi".to_owned();
        let mut minigame_enabled = true;

        let cfg_path = root_dir.join("config.yml");
        if let Ok(raw) = fs::read_to_string(&cfg_path)
            && let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
        {
            if let Some(lang) = val.get("lang").and_then(serde_yaml::Value::as_str) {
                language = lang.to_ascii_lowercase();
            }
            if let Some(b) = val
                .get("mechanics")
                .and_then(|m| m.get("fishing-wait-time"))
                .and_then(|_| val.get("minigame-enabled"))
                .and_then(serde_yaml::Value::as_bool)
            {
                minigame_enabled = b;
            }
        }

        let mut items = BTreeMap::new();
        let item_dir = root_dir.join("contents").join("item");
        if item_dir.is_dir()
            && let Ok(rd) = fs::read_dir(&item_dir)
        {
            let mut files: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"))
                })
                .collect();
            files.sort();
            for file in files {
                let is_munchies = file
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.to_ascii_lowercase().contains("munchies"));
                if let Ok(raw) = fs::read_to_string(&file)
                    && let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
                    && let Some(map) = doc.as_mapping()
                {
                    for (k, v) in map {
                        let Some(id) = k.as_str() else { continue };
                        if id == "vanilla" || !v.is_mapping() {
                            continue;
                        }
                        if let Some(def) = parse_fish_item(id, v, is_munchies) {
                            items.insert(id.to_owned(), def);
                        }
                    }
                }
            }
        }

        let mut competitions = BTreeMap::new();
        let comp_dir = root_dir.join("contents").join("competition");
        if comp_dir.is_dir()
            && let Ok(rd) = fs::read_dir(&comp_dir)
        {
            for entry in rd.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"))
                    && let Ok(raw) = fs::read_to_string(&path)
                    && let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
                    && let Some(map) = doc.as_mapping()
                {
                    for (k, v) in map {
                        let Some(id) = k.as_str() else { continue };
                        let goal = v
                            .get("goal")
                            .and_then(serde_yaml::Value::as_str)
                            .unwrap_or("CATCH_AMOUNT")
                            .to_owned();
                        let duration_secs = v
                            .get("duration")
                            .and_then(serde_yaml::Value::as_u64)
                            .unwrap_or(300);
                        let min_players = v
                            .get("min-players")
                            .and_then(serde_yaml::Value::as_u64)
                            .unwrap_or(1) as usize;
                        competitions.insert(
                            id.to_owned(),
                            CompetitionDef {
                                id: id.to_owned(),
                                goal,
                                duration_secs,
                                min_players,
                            },
                        );
                    }
                }
            }
        }

        let mut translations = BTreeMap::new();
        for (loc, default_raw) in [("en", DEFAULT_EN_YML), ("vi", DEFAULT_VI_YML)] {
            let mut flat = BTreeMap::new();
            if let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(default_raw) {
                flatten_yaml("", &val, &mut flat);
            }
            let disk_path = data_dir.join("lang").join(format!("{loc}.yml"));
            if disk_path.is_file() {
                if let Ok(raw) = fs::read_to_string(&disk_path)
                    && let Ok(val) = serde_yaml::from_str::<serde_yaml::Value>(&raw)
                {
                    flatten_yaml("", &val, &mut flat);
                }
            } else {
                if let Some(parent) = disk_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&disk_path, default_raw);
            }
            translations.insert(loc.to_owned(), flat);
        }

        let rods = load_gear_dir(&root_dir.join("contents").join("rod"));
        let baits = load_gear_dir(&root_dir.join("contents").join("bait"));

        Self {
            root_dir,
            language,
            items,
            rods,
            baits,
            competitions,
            translations,
            minigame_enabled,
            comp_reward_money: 200.0,
        }
    }

    /// Looks up a translation string substituting `%key%` placeholders.
    #[must_use]
    pub fn tr(&self, key: &str, args: &[(&str, &str)]) -> String {
        let active = if self.language.starts_with("en") {
            "en"
        } else {
            "vi"
        };
        let mut out = self
            .translations
            .get(active)
            .and_then(|m| m.get(key))
            .or_else(|| self.translations.get("en").and_then(|m| m.get(key)))
            .cloned()
            .unwrap_or_else(|| key.to_owned());
        for (k, v) in args {
            out = out.replace(&format!("%{k}%"), v);
        }
        out
    }
}

fn parse_fish_item(id: &str, v: &serde_yaml::Value, is_munchies: bool) -> Option<FishItemDef> {
    let raw_mat = v
        .get("material")
        .and_then(serde_yaml::Value::as_str)
        .unwrap_or("cod");
    let material = if raw_mat.contains(':') {
        raw_mat.to_ascii_lowercase()
    } else {
        format!("minecraft:{}", raw_mat.to_ascii_lowercase())
    };
    let raw_name = v
        .get("display")
        .and_then(|d| d.get("name"))
        .and_then(serde_yaml::Value::as_str)
        .or_else(|| v.get("nick").and_then(serde_yaml::Value::as_str))
        .unwrap_or(id);
    let lore = v
        .get("display")
        .and_then(|d| d.get("lore"))
        .and_then(serde_yaml::Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(serde_yaml::Value::as_str)
                .map(mini_to_legacy)
                .collect()
        })
        .unwrap_or_default();
    let (min_size, max_size) = match v.get("size").and_then(serde_yaml::Value::as_str) {
        Some(s) => parse_range(s),
        None => (10.0, 30.0),
    };
    let base_price = v
        .get("price")
        .and_then(|p| p.get("base"))
        .and_then(serde_yaml::Value::as_f64)
        .unwrap_or(5.0);
    let size_bonus_price = v
        .get("price")
        .and_then(|p| p.get("bonus"))
        .and_then(serde_yaml::Value::as_f64)
        .unwrap_or(0.25);
    let show_in_journal = v
        .get("show-in-fishfinder")
        .and_then(serde_yaml::Value::as_bool)
        .unwrap_or(true);
    let minigame_enabled = !v
        .get("disable-game")
        .and_then(serde_yaml::Value::as_bool)
        .unwrap_or(false);
    let seasons = v
        .get("seasons")
        .and_then(serde_yaml::Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(serde_yaml::Value::as_str)
                .map(|s| s.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let weight = v
        .get("weight")
        .and_then(serde_yaml::Value::as_f64)
        .unwrap_or(10.0)
        .max(0.1);
    let item_model = v
        .get("item-model")
        .and_then(serde_yaml::Value::as_str)
        .map(str::to_owned)
        .or_else(|| is_munchies.then(|| format!("munchies:{id}")));

    Some(FishItemDef {
        id: id.to_owned(),
        material,
        display_name: mini_to_legacy(raw_name),
        lore,
        min_size,
        max_size,
        base_price,
        size_bonus_price,
        show_in_journal,
        seasons,
        weight,
        minigame_enabled,
        item_model,
    })
}

fn parse_range(raw: &str) -> (f64, f64) {
    if let Some((a, b)) = raw.split_once('~') {
        let min = a.trim().parse::<f64>().unwrap_or(10.0).max(0.1);
        let max = b.trim().parse::<f64>().unwrap_or(min).max(min);
        (min, max)
    } else {
        let v = raw.trim().parse::<f64>().unwrap_or(15.0).max(0.1);
        (v, v)
    }
}

/// Converts common MiniMessage tags used in `CustomFishing` YAMLs to clean legacy `§` codes.
#[must_use]
pub fn mini_to_legacy(input: &str) -> String {
    let mut out = input.to_owned();
    for (tag, code) in [
        ("<black>", "§0"),
        ("<dark_blue>", "§1"),
        ("<dark_green>", "§2"),
        ("<dark_aqua>", "§3"),
        ("<dark_red>", "§4"),
        ("<dark_purple>", "§5"),
        ("<gold>", "§6"),
        ("<gray>", "§7"),
        ("<dark_gray>", "§8"),
        ("<blue>", "§9"),
        ("<green>", "§a"),
        ("<aqua>", "§b"),
        ("<red>", "§c"),
        ("<light_purple>", "§d"),
        ("<yellow>", "§e"),
        ("<white>", "§f"),
        ("<b>", "§l"),
        ("<bold>", "§l"),
        ("<i>", "§o"),
        ("<italic>", "§o"),
        ("</b>", "§r"),
        ("</i>", "§r"),
        ("</bold>", "§r"),
        ("</italic>", "§r"),
        ("</aqua>", "§r"),
        ("</gold>", "§r"),
        ("</gray>", "§r"),
        ("</green>", "§r"),
        ("</yellow>", "§r"),
        ("</white>", "§r"),
        ("</red>", "§r"),
        ("</blue>", "§r"),
    ] {
        if out.contains(tag) {
            out = out.replace(tag, code);
        }
    }
    // Strip any remaining `<#rrggbb>` or `</#rrggbb>` tags cleanly.
    let mut cleaned = String::with_capacity(out.len());
    let mut chars = out.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' && matches!(chars.peek(), Some('#') | Some('/')) {
            for nc in chars.by_ref() {
                if nc == '>' {
                    break;
                }
            }
            continue;
        }
        cleaned.push(c);
    }
    cleaned.replace('&', "§")
}

fn load_gear_dir(dir: &Path) -> BTreeMap<String, GearModifierDef> {
    let mut out = BTreeMap::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("yml") || e.eq_ignore_ascii_case("yaml"))
        })
        .collect();
    files.sort();
    for file in files {
        let Ok(raw) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&raw) else {
            continue;
        };
        let Some(map) = doc.as_mapping() else {
            continue;
        };
        for (k, v) in map {
            let Some(id) = k.as_str() else { continue };
            if !v.is_mapping() {
                continue;
            }
            let mut def = GearModifierDef {
                id: id.to_owned(),
                custom_model_data: v
                    .get("custom-model-data")
                    .and_then(serde_yaml::Value::as_i64)
                    .map(|n| n as i32),
                difficulty_delta: 0.0,
                size_multiplier: 1.0,
                wait_time_multiplier: 1.0,
                game_time_delta_secs: 0.0,
            };
            if let Some(effs) = v.get("effects").and_then(serde_yaml::Value::as_mapping) {
                for (_, ev) in effs {
                    let Some(ty) = ev.get("type").and_then(serde_yaml::Value::as_str) else {
                        continue;
                    };
                    let val = ev.get("value").and_then(serde_yaml::Value::as_f64).or_else(|| {
                        ev.get("value")
                            .and_then(serde_yaml::Value::as_str)
                            .and_then(|s| s.trim().parse::<f64>().ok())
                    });
                    if let Some(num) = val {
                        match ty {
                            "difficulty" => def.difficulty_delta += num,
                            "size-multiplier" => def.size_multiplier *= num.max(0.1),
                            "wait-time-multiplier" => def.wait_time_multiplier *= num.max(0.1),
                            "game-time" => def.game_time_delta_secs += num,
                            _ => {}
                        }
                    }
                }
            }
            out.insert(id.to_owned(), def);
        }
    }
    out
}

fn flatten_yaml(prefix: &str, val: &serde_yaml::Value, out: &mut BTreeMap<String, String>) {
    match val {
        serde_yaml::Value::Mapping(m) => {
            for (k, v) in m {
                if let Some(ks) = k.as_str() {
                    let next = if prefix.is_empty() {
                        ks.to_owned()
                    } else {
                        format!("{prefix}.{ks}")
                    };
                    flatten_yaml(&next, v, out);
                }
            }
        }
        serde_yaml::Value::String(s) => {
            out.insert(prefix.to_owned(), s.clone());
        }
        other => {
            if !prefix.is_empty()
                && let Ok(s) = serde_yaml::to_string(other)
            {
                out.insert(prefix.to_owned(), s.trim().to_owned());
            }
        }
    }
}
