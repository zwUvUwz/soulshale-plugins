//! Localized material/enchantment/potion/entity names from `Translations/Items/items_*.yml`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Case-insensitive registry of localized item, enchantment, potion, and entity names.
#[derive(Clone, Debug, Default)]
pub struct ItemNameRegistry {
    entries: HashMap<String, String>,
    fallback_entries: HashMap<String, String>,
}

impl ItemNameRegistry {
    /// Loads `Translations/Items/items_<lang>.yml` with `items_EN.yml` fallback.
    pub fn load(base_dir: &Path, fallback_dir: &Path, language: &str) -> Self {
        let lang = language.trim().to_ascii_uppercase();
        let mut entries = HashMap::new();
        let mut fallback_entries = HashMap::new();

        load_items_file(base_dir, fallback_dir, "EN", &mut fallback_entries);
        if lang == "EN" {
            entries = fallback_entries.clone();
        } else {
            load_items_file(base_dir, fallback_dir, &lang, &mut entries);
        }

        Self {
            entries,
            fallback_entries,
        }
    }

    /// Creates a registry directly from YAML strings (useful for tests).
    pub fn from_yaml(primary_yaml: Option<&str>, en_yaml: Option<&str>) -> Self {
        let mut entries = HashMap::new();
        let mut fallback_entries = HashMap::new();
        if let Some(y) = en_yaml {
            let _ = parse_items_yaml(y, &mut fallback_entries);
        }
        if let Some(y) = primary_yaml {
            let _ = parse_items_yaml(y, &mut entries);
        }
        Self {
            entries,
            fallback_entries,
        }
    }

    /// Total unique entries across primary and fallback tables.
    pub fn len(&self) -> usize {
        if self.entries.is_empty() {
            return self.fallback_entries.len();
        }
        let mut count = self.entries.len();
        for k in self.fallback_entries.keys() {
            if !self.entries.contains_key(k) {
                count += 1;
            }
        }
        count
    }

    /// Returns `true` when no entries are loaded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.fallback_entries.is_empty()
    }

    /// Resolves a key (accepts `DIAMOND_SWORD`, `diamond_sword`, or `minecraft:diamond_sword`).
    /// Falls back to Title Case when no translation exists.
    pub fn display_name(&self, key: &str) -> String {
        let normalized = normalize_key(key);
        if let Some(v) = self.entries.get(&normalized) {
            return v.clone();
        }
        if let Some(v) = self.fallback_entries.get(&normalized) {
            return v.clone();
        }
        title_case(&normalized)
    }
}

fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_ns = trimmed
        .strip_prefix("minecraft:")
        .or_else(|| trimmed.strip_prefix("MINECRAFT:"))
        .unwrap_or(trimmed);
    without_ns.to_ascii_uppercase()
}

fn title_case(upper_snake: &str) -> String {
    upper_snake
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = String::with_capacity(part.len());
                    word.push(first.to_ascii_uppercase());
                    for ch in chars {
                        word.push(ch.to_ascii_lowercase());
                    }
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn load_items_file(
    base_dir: &Path,
    fallback_dir: &Path,
    lang: &str,
    out: &mut HashMap<String, String>,
) {
    let filename = format!("items_{lang}.yml");
    let candidates = [
        base_dir.join("Translations").join("Items").join(&filename),
        fallback_dir
            .join("Translations")
            .join("Items")
            .join(&filename),
    ];
    for path in candidates {
        if let Ok(raw) = fs::read_to_string(&path)
            && parse_items_yaml(&raw, out).is_ok()
        {
            return;
        }
    }
}

fn parse_items_yaml(raw: &str, out: &mut HashMap<String, String>) -> Result<(), String> {
    let map: HashMap<String, serde_yaml::Value> =
        serde_yaml::from_str(raw).map_err(|e| e.to_string())?;
    for (k, v) in map {
        if let serde_yaml::Value::String(s) = v {
            out.insert(normalize_key(&k), s);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_material_keys_case_insensitively_with_fallback() {
        let vi = "DIAMOND_SWORD: Kiếm Kim Cương\n";
        let en = "DIAMOND_SWORD: Diamond Sword\nACACIA_BOAT: Acacia Boat\n";
        let reg = ItemNameRegistry::from_yaml(Some(vi), Some(en));
        assert_eq!(reg.len(), 2);
        assert_eq!(reg.display_name("minecraft:diamond_sword"), "Kiếm Kim Cương");
        assert_eq!(reg.display_name("acacia_boat"), "Acacia Boat");
        assert_eq!(reg.display_name("NETHERITE_PICKAXE"), "Netherite Pickaxe");
    }
}
