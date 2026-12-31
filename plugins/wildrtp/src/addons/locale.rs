//! Localization loader for `BetterRTPAddons/lang/*.yml` with legacy `&` and MiniMessage rendering.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value as YamlValue;
use soulshale_plugin::Text;

/// Built-in default English messages matching `BetterRTPAddons/lang/en.yml` 1:1.
const DEFAULT_MESSAGES: &[(&str, &str)] = &[
    (
        "Flashback.Warning",
        "&7This random teleport was temporary! You were teleported back to your original location.",
    ),
    (
        "Portals.Created.Confirmation.Default",
        "&7Portal &a%name% &7has been created!",
    ),
    (
        "Portals.Created.Confirmation.Destination",
        "&7Portal &a%name% &7has been created, it's headed for the world \"%world%\"",
    ),
    (
        "Portals.Created.Invalid",
        "&7Portal location was not setup, please create a region!",
    ),
    (
        "Portals.Created.Name",
        "&7Please provide a name for this portal!",
    ),
    (
        "Portals.Created.Duplicate",
        "&7This name is already being used for another portal, please choose another!",
    ),
    ("Portals.Location.1", "&7Location &a1 &7has been set to %location%"),
    ("Portals.Location.2", "&7Location &a2 &7has been set to %location%"),
    (
        "Portals.Location.Ready",
        "&7Region has been created, please execute `/%command% portals create <portal_name> [world]` to create a new portal!",
    ),
    (
        "Portals.Location.Look",
        "&7Please look towards a block and try again!",
    ),
    ("Portals.Remove.Confirm", "&cPortal &7%name% &chas been removed!"),
    (
        "Portals.Remove.None",
        "&cNo portal by the name &7%name% &cexist!",
    ),
    (
        "Portals.List.Prefix",
        "&e&m-----&6&l BetterRTP &7&lAddons &8| Portals List &e&m-----",
    ),
    ("Portals.List.Portal", " &7- &6%name% &8| &7%location%"),
    (
        "Portals.List.None",
        "&7There are no portals! &8Create one with `/%command% portals create`",
    ),
    (
        "Portals.Usage.Base",
        "&cUsage: &7/%command% portals <remove, create, loc1, loc2, list>",
    ),
    (
        "Portals.Usage.Remove",
        "&cUsage: &7/%command% portals remove <portal_name>",
    ),
    ("MagicStick.Give", "&dMagic Stick&7 has been given to &a%player%"),
    ("MagicStick.Given", "&7A &dMagic Stick&7 has been given to you"),
    (
        "MagicStick.Player",
        "&cWhoops! &7Seems like there is no player by the name of &a%player% &7online!",
    ),
    (
        "Addons.List.Prefix",
        "&e&m-----&6&l BetterRTP &7&lAddons &8| Addons Info &e&m-----",
    ),
    ("Addons.List.Enabled", " &7- &e%addon% &7- &aEnabled"),
    ("Addons.List.Disabled", " &7- &e%addon% &7- &cDisabled"),
    (
        "Help.Portals",
        " &7- &e/%command% portals <loc1, loc2, create, remove, list> [args...] &7- Setup an rtp portal",
    ),
    (
        "Help.MagicStick",
        " &7- &e/%command% magicstick [player] &7- Give a magic stick to a player",
    ),
    (
        "Help.Addons",
        " &7- &e/%command% <list|info|reload|logger|flashback|version> &7- Manage addons",
    ),
];

/// Flattened dot-key localization registry.
#[derive(Clone, Debug)]
pub struct LocaleRegistry {
    language_file: String,
    source_path: Option<PathBuf>,
    messages: BTreeMap<String, String>,
}

impl LocaleRegistry {
    /// Loads `<language_file>` from `primary_dir/lang`, then `fallback_dir/lang`,
    /// falling back to `en.yml` and built-in defaults.
    pub fn load(primary_dir: &Path, fallback_dir: &Path, language_file: &str) -> Self {
        let mut messages: BTreeMap<String, String> = DEFAULT_MESSAGES
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();

        let normalized = normalize_lang_file(language_file);
        let candidates = [
            primary_dir.join("lang").join(&normalized),
            primary_dir.join("lang").join("en.yml"),
            fallback_dir.join("lang").join(&normalized),
            fallback_dir.join("lang").join("en.yml"),
        ];

        let mut source_path = None;
        for path in candidates {
            if path.is_file()
                && let Ok(raw) = fs::read_to_string(&path)
                && let Ok(yaml) = serde_yaml::from_str::<YamlValue>(&raw)
            {
                flatten_yaml("", &yaml, &mut messages);
                source_path = Some(path);
                break;
            }
        }

        Self {
            language_file: normalized,
            source_path,
            messages,
        }
    }

    /// Returns the active language file name (e.g. `en.yml`).
    pub fn language_file(&self) -> &str {
        &self.language_file
    }

    /// Returns the filesystem path from which messages were loaded, if any.
    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// Looks up a raw message template by dot-key and replaces both `%key%` and `{key}` tokens.
    pub fn raw(&self, key: &str, replacements: &[(&str, &str)]) -> String {
        let mut template = self
            .messages
            .get(key)
            .cloned()
            .unwrap_or_else(|| key.to_owned());
        for (k, v) in replacements {
            template = template.replace(&format!("%{k}%"), v);
            template = template.replace(&format!("{{{k}}}"), v);
        }
        template
    }

    /// Renders a localized message into a Soulshale [`Text`] component.
    pub fn text(&self, key: &str, replacements: &[(&str, &str)]) -> Text {
        render_text(&self.raw(key, replacements))
    }
}

/// Renders a formatted string supporting `&` legacy codes, `§` legacy codes, or MiniMessage tags.
pub fn render_text(raw: &str) -> Text {
    if raw.contains('&') {
        Text::legacy(raw)
    } else if raw.contains('§') {
        Text::legacy_section(raw)
    } else if raw.contains('<') && raw.contains('>') {
        Text::mini(raw)
    } else {
        Text::plain(raw)
    }
}

fn normalize_lang_file(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "en.yml".to_owned();
    }
    if trimmed.ends_with(".yml") || trimmed.ends_with(".yaml") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.yml")
    }
}

fn flatten_yaml(prefix: &str, value: &YamlValue, out: &mut BTreeMap<String, String>) {
    match value {
        YamlValue::Mapping(map) => {
            for (k, v) in map {
                let Some(seg) = k
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| k.as_i64().map(|n| n.to_string()))
                else {
                    continue;
                };
                let next = if prefix.is_empty() {
                    seg
                } else {
                    format!("{prefix}.{seg}")
                };
                flatten_yaml(&next, v, out);
            }
        }
        YamlValue::String(s) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), s.clone());
        }
        _ => {}
    }
}
