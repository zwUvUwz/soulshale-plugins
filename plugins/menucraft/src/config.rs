//! Configuration discovery, recursive YAML menu loading, and persistent player meta store.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use abi_support::menu::PlayerKey;
use serde::{Deserialize, Serialize};
use soulshale_plugin::abi::Uuid;

use crate::schema::{GuiMenuConfig, MainConfig, parse_main_config, parse_menu_yaml};

/// Typed player meta value stored by `[meta]` actions and checked by `has meta` requirements.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value")]
pub enum MetaValue {
    String(String),
    Integer(i64),
    Double(f64),
    Boolean(bool),
}

impl MetaValue {
    /// Parses a DeluxeMenus meta type + raw string value.
    pub fn parse(meta_type: &str, raw: &str) -> Result<Self, String> {
        match meta_type.trim().to_ascii_uppercase().as_str() {
            "STRING" | "STR" => Ok(Self::String(raw.to_owned())),
            "INTEGER" | "INT" | "LONG" => raw
                .trim()
                .parse::<i64>()
                .map(Self::Integer)
                .map_err(|_| format!("invalid integer meta value '{raw}'")),
            "DOUBLE" | "FLOAT" | "NUMBER" => raw
                .trim()
                .parse::<f64>()
                .map(Self::Double)
                .map_err(|_| format!("invalid double meta value '{raw}'")),
            "BOOLEAN" | "BOOL" => match raw.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Ok(Self::Boolean(true)),
                "false" | "0" | "no" => Ok(Self::Boolean(false)),
                _ => Err(format!("invalid boolean meta value '{raw}'")),
            },
            other => Err(format!("unknown meta type '{other}'")),
        }
    }

    /// String rendering for placeholders and `/dm meta show`.
    #[must_use]
    pub fn display_string(&self) -> String {
        match self {
            Self::String(s) => s.clone(),
            Self::Integer(v) => v.to_string(),
            Self::Double(v) => v.to_string(),
            Self::Boolean(b) => b.to_string(),
        }
    }

    /// Numeric representation, if convertible.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(v) => Some(*v as f64),
            Self::Double(v) => Some(*v),
            Self::String(s) => s.trim().parse::<f64>().ok(),
            Self::Boolean(_) => None,
        }
    }
}

/// Resolved config root and loaded menus.
#[derive(Clone, Debug, Default)]
pub struct MenuRegistry {
    /// Directory containing `config.yml` and `gui_menus/`.
    pub config_dir: PathBuf,
    /// Parsed `config.yml`.
    pub config: MainConfig,
    /// Loaded menus keyed by lowercase menu id.
    pub menus: HashMap<String, GuiMenuConfig>,
    /// Preserved insertion/sorted order of menu ids.
    pub menu_order: Vec<String>,
    /// Lowercase command alias -> lowercase menu id.
    pub aliases: HashMap<String, String>,
    /// Load warnings accumulated while loading individual menus.
    pub warnings: Vec<String>,
}

impl MenuRegistry {
    /// Resolves the DeluxeMenus config directory sibling to `data_dir`, falling back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(plugins_dir) = data_dir.parent() {
            let sibling = plugins_dir.join("DeluxeMenus");
            if sibling.join("config.yml").is_file() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml` and all referenced `gui_menus/**/*.yml` from `config_dir`.
    pub fn load_from_dir(config_dir: &Path) -> Result<Self, String> {
        let mut reg = Self {
            config_dir: config_dir.to_path_buf(),
            ..Self::default()
        };
        let cfg_path = config_dir.join("config.yml");
        if !cfg_path.is_file() {
            reg.warnings.push(format!(
                "config.yml not found at {} (loaded 0 menus)",
                cfg_path.display()
            ));
            return Ok(reg);
        }
        let cfg_raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed to read {}: {e}", cfg_path.display()))?;
        let main_cfg = parse_main_config(&cfg_raw)?;
        let gui_root = config_dir.join("gui_menus");

        let mut loaded_ids = Vec::new();
        for (menu_id, rel_file) in &main_cfg.gui_menus {
            let file_path = gui_root.join(rel_file);
            if !file_path.is_file() {
                reg.warnings.push(format!(
                    "menu '{menu_id}' references missing file {}",
                    file_path.display()
                ));
                continue;
            }
            match load_single_menu(menu_id, &file_path) {
                Ok(menu) => {
                    let key = menu_id.to_ascii_lowercase();
                    for alias in &menu.open_commands_aliases {
                        let norm = alias.trim().to_ascii_lowercase();
                        if !norm.is_empty() {
                            reg.aliases.entry(norm).or_insert_with(|| key.clone());
                        }
                    }
                    loaded_ids.push(menu_id.clone());
                    reg.menus.insert(key, menu);
                }
                Err(e) => reg.warnings.push(format!("failed to load menu '{menu_id}': {e}")),
            }
        }
        loaded_ids.sort();
        reg.menu_order = loaded_ids;
        reg.config = main_cfg;
        Ok(reg)
    }

    /// Reloads a single menu by id or alias, updating it in place.
    pub fn reload_single(&mut self, menu_id: &str) -> Result<String, String> {
        let lower = menu_id.to_ascii_lowercase();
        let target_id = self
            .menu_order
            .iter()
            .find(|m| m.to_ascii_lowercase() == lower)
            .cloned()
            .or_else(|| {
                self.aliases
                    .get(&lower)
                    .and_then(|k| self.menus.get(k))
                    .map(|m| m.id.clone())
            })
            .ok_or_else(|| format!("menu '{menu_id}' not found"))?;
        let rel_file = self
            .config
            .gui_menus
            .get(&target_id)
            .ok_or_else(|| format!("menu '{target_id}' has no configured file"))?
            .clone();
        let path = self.config_dir.join("gui_menus").join(rel_file);
        let menu = load_single_menu(&target_id, &path)?;
        let key = target_id.to_ascii_lowercase();
        self.aliases.retain(|_, v| v != &key);
        for alias in &menu.open_commands_aliases {
            let norm = alias.trim().to_ascii_lowercase();
            if !norm.is_empty() {
                self.aliases.entry(norm).or_insert_with(|| key.clone());
            }
        }
        self.menus.insert(key, menu);
        Ok(target_id)
    }

    /// Looks up a menu by exact id or command alias (case-insensitive).
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&GuiMenuConfig> {
        let key = name.trim().to_ascii_lowercase();
        self.menus
            .get(&key)
            .or_else(|| self.aliases.get(&key).and_then(|id| self.menus.get(id)))
    }

    /// Returns unique ASCII single-word command literals declared with `register_command: true`.
    ///
    /// Skips aliases owned by dedicated Soulshale plugins (`chatcolor`, `glowfx`, `discordsrv`,
    /// `adminsuite`) so `menucraft` doesn't fight over `/chatcolor`, `/chatcolors`, `/glow`,
    /// `/link`, or `/rules` at boot. (Menus remain accessible via `/dm open <menu>` and their
    /// non-conflicting aliases like `/links`, `/eglow`, `/glowing`, etc.)
    #[must_use]
    pub fn registerable_open_commands(&self) -> Vec<String> {
        let reserved = [
            "dm",
            "deluxemenus",
            "deluxemenu",
            "dmenu",
            "chatcolor",
            "chatcolors",
            "glow",
            "link",
            "rules",
            "rtp",
            "wild",
        ];
        let mut cmds = Vec::new();
        for menu in self.menus.values() {
            if !menu.register_command {
                continue;
            }
            for alias in &menu.open_commands_aliases {
                let norm = alias.trim().to_ascii_lowercase();
                if is_valid_command_literal(&norm)
                    && !reserved.contains(&norm.as_str())
                    && !cmds.contains(&norm)
                {
                    cmds.push(norm);
                }
            }
        }
        cmds.sort();
        cmds
    }
}

/// Checks whether a command alias is safe to register as a Brigadier literal.
#[must_use]
pub fn is_valid_command_literal(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn load_single_menu(id: &str, path: &Path) -> Result<GuiMenuConfig, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    parse_menu_yaml(id, &path.display().to_string(), &raw)
}

/// Persistent per-player key-value metadata store (`meta.json`).
#[derive(Clone, Debug, Default)]
pub struct MetaStore {
    entries: HashMap<PlayerKey, HashMap<String, MetaValue>>,
}

impl MetaStore {
    /// Loads metadata from `path`, returning an empty store when absent.
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(map) = serde_json::from_str::<HashMap<String, HashMap<String, MetaValue>>>(&raw)
        else {
            return Self::default();
        };
        let mut entries = HashMap::new();
        for (k, v) in map {
            if let Some(pk) = parse_player_key(&k) {
                entries.insert(pk, v);
            }
        }
        Self { entries }
    }

    /// Saves metadata to `path` atomically (best-effort create parent dir).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
        let mut serializable = HashMap::new();
        for (pk, map) in &self.entries {
            serializable.insert(format!("{:016x}{:016x}", pk.hi, pk.lo), map.clone());
        }
        let json = serde_json::to_string_pretty(&serializable)
            .map_err(|e| format!("serialize meta failed: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| format!("write temp meta failed: {e}"))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).map_err(|e| format!("rename meta failed: {e}"))
    }

    /// Gets a player meta entry.
    #[must_use]
    pub fn get(&self, player: Uuid, key: &str) -> Option<&MetaValue> {
        self.entries
            .get(&PlayerKey::from(player))
            .and_then(|m| m.get(&key.to_ascii_lowercase()))
    }

    /// Sets a player meta entry.
    pub fn set(&mut self, player: Uuid, key: &str, value: MetaValue) {
        self.entries
            .entry(PlayerKey::from(player))
            .or_default()
            .insert(key.to_ascii_lowercase(), value);
    }

    /// Removes a player meta entry.
    pub fn remove(&mut self, player: Uuid, key: &str) -> Option<MetaValue> {
        self.entries
            .get_mut(&PlayerKey::from(player))
            .and_then(|m| m.remove(&key.to_ascii_lowercase()))
    }

    /// Adds `delta` to an integer or double meta entry (creating it at `delta` if absent).
    pub fn add(&mut self, player: Uuid, key: &str, meta_type: &str, delta: f64) -> Result<MetaValue, String> {
        let lower = key.to_ascii_lowercase();
        let current = self.get(player, &lower).and_then(MetaValue::as_f64).unwrap_or(0.0);
        let next = if meta_type.eq_ignore_ascii_case("INTEGER") || meta_type.eq_ignore_ascii_case("INT") {
            MetaValue::Integer((current + delta) as i64)
        } else {
            MetaValue::Double(current + delta)
        };
        self.set(player, &lower, next.clone());
        Ok(next)
    }

    /// Lists all meta entries for `player`.
    #[must_use]
    pub fn list(&self, player: Uuid) -> Vec<(String, MetaValue)> {
        let Some(map) = self.entries.get(&PlayerKey::from(player)) else {
            return Vec::new();
        };
        let mut out: Vec<(String, MetaValue)> =
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

fn parse_player_key(hex_id: &str) -> Option<PlayerKey> {
    if hex_id.len() != 32 {
        return None;
    }
    let hi = u64::from_str_radix(&hex_id[0..16], 16).ok()?;
    let lo = u64::from_str_radix(&hex_id[16..32], 16).ok()?;
    Some(PlayerKey { hi, lo })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_store_crud_and_command_literal_validation() {
        assert!(is_valid_command_literal("menu"));
        assert!(is_valid_command_literal("chatcolor_custom"));
        assert!(!is_valid_command_literal("chatcolor menu"));
        assert!(!is_valid_command_literal("luật"));

        let mut store = MetaStore::default();
        let p = Uuid { hi: 1, lo: 2 };
        store.set(p, "Rank", MetaValue::String("VIP".into()));
        assert_eq!(store.get(p, "rank"), Some(&MetaValue::String("VIP".into())));
        let added = store.add(p, "points", "INTEGER", 10.0).expect("add");
        assert_eq!(added, MetaValue::Integer(10));
        let sub = store.add(p, "points", "INTEGER", -3.0).expect("sub");
        assert_eq!(sub, MetaValue::Integer(7));
        assert!(store.remove(p, "rank").is_some());
        assert_eq!(store.list(p).len(), 1);
    }
}
