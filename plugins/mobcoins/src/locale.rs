//! Locale loader and MiniMessage + Coins custom tag formatter (`<up>`, `<down>`, `<money>`,
//! `<coins>`, `<var>`, `<error>`).

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use soulshale_plugin::Text;

/// Loaded translation table with `en-US` fallback.
#[derive(Clone, Debug)]
pub struct Locale {
    lang: String,
    entries: HashMap<String, String>,
    fallback: HashMap<String, String>,
}

impl Default for Locale {
    fn default() -> Self {
        Self {
            lang: "en-US".to_owned(),
            entries: HashMap::new(),
            fallback: builtin_en_us(),
        }
    }
}

impl Locale {
    /// Loads `Coins/locale/<lang>.json` (or `<data_dir>/locale/<lang>.json`), falling back to
    /// `en-US.json` and embedded defaults.
    pub fn load(locale_dir: Option<&Path>, lang: &str) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut fallback = builtin_en_us();

        if let Some(dir) = locale_dir {
            let en_path = dir.join("en-US.json");
            if en_path.is_file() {
                match load_json_map(&en_path) {
                    Ok(map) => fallback.extend(map),
                    Err(e) => warnings.push(format!(
                        "failed to load fallback locale {}: {e}",
                        en_path.display()
                    )),
                }
            }

            let target_path = dir.join(format!("{lang}.json"));
            if target_path.is_file() {
                match load_json_map(&target_path) {
                    Ok(entries) => {
                        return (
                            Self {
                                lang: lang.to_owned(),
                                entries,
                                fallback,
                            },
                            warnings,
                        );
                    }
                    Err(e) => {
                        warnings.push(format!(
                            "failed to load locale {}: {e}; falling back to en-US",
                            target_path.display()
                        ));
                    }
                }
            } else if lang != "en-US" {
                warnings.push(format!(
                    "locale '{lang}' not found in {}; falling back to en-US",
                    dir.display()
                ));
            }
        }

        (
            Self {
                lang: if locale_dir.is_some() {
                    lang.to_owned()
                } else {
                    "en-US".to_owned()
                },
                entries: HashMap::new(),
                fallback,
            },
            warnings,
        )
    }

    /// Parses a JSON string directly (useful for tests).
    pub fn from_json_str(lang: &str, json: &str) -> Result<Self, String> {
        let entries: HashMap<String, String> =
            serde_json::from_str(json).map_err(|e| format!("invalid locale JSON: {e}"))?;
        Ok(Self {
            lang: lang.to_owned(),
            entries,
            fallback: builtin_en_us(),
        })
    }

    /// Active language code.
    pub fn lang(&self) -> &str {
        &self.lang
    }

    /// Number of loaded primary entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the primary table is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up a raw template string by key, falling back to `en-US`, then the key itself.
    pub fn raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries
            .get(key)
            .or_else(|| self.fallback.get(key))
            .map(String::as_str)
            .unwrap_or(key)
    }

    /// Formats a translation key with `{name}` placeholder substitutions into a raw MiniMessage
    /// string (with Coins custom tags expanded).
    pub fn format_raw(&self, key: &str, replacements: &[(&str, &str)]) -> String {
        let mut out = self.raw(key).to_owned();
        for (k, v) in replacements {
            let needle = format!("{{{k}}}");
            out = out.replace(&needle, v);
        }
        expand_coins_tags(&out)
    }

    /// Formats a translation key into a Soulshale [`Text`] component.
    pub fn text(&self, key: &str, replacements: &[(&str, &str)]) -> Text {
        Text::mini(&self.format_raw(key, replacements))
    }

    /// Lists available locale codes inside `locale_dir`.
    pub fn available_languages(locale_dir: Option<&Path>) -> Vec<String> {
        let Some(dir) = locale_dir else {
            return vec!["en-US".to_owned()];
        };
        let Ok(read) = fs::read_dir(dir) else {
            return vec!["en-US".to_owned()];
        };
        let mut langs: Vec<String> = read
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        langs.sort();
        if langs.is_empty() {
            langs.push("en-US".to_owned());
        }
        langs
    }
}

/// Expands Coins-specific MiniMessage tags into standard Adventure hex color tags.
///
/// Exact palette matching `Coins-1.16.4`:
/// - `<up>` -> `<#69FF59>`
/// - `<down>` -> `<#FF6666>`
/// - `<money>` -> `<#FDE047>`
/// - `<coins>` -> `<#FFC512>`
/// - `<var>` -> `<#7DD3FC>`
/// - `<error>` -> `<#FF5555>`
pub fn expand_coins_tags(input: &str) -> String {
    let mut out = input.to_owned();
    const TAGS: &[(&str, &str)] = &[
        ("up", "#69FF59"),
        ("down", "#FF6666"),
        ("money", "#FDE047"),
        ("coins", "#FFC512"),
        ("var", "#7DD3FC"),
        ("error", "#FF5555"),
    ];
    for &(tag, hex) in TAGS {
        out = out.replace(&format!("<{tag}>"), &format!("<{hex}>"));
        out = out.replace(&format!("</{tag}>"), &format!("</{hex}>"));
    }
    out
}

/// Formats an arbitrary config template (e.g. `pickup-message`, `dropped-coin-name`) with
/// `{key}` placeholders and Coins custom tags into a [`Text`].
pub fn format_template(template: &str, replacements: &[(&str, &str)]) -> Text {
    let mut out = template.to_owned();
    for (k, v) in replacements {
        let needle = format!("{{{k}}}");
        out = out.replace(&needle, v);
    }
    Text::mini(&expand_coins_tags(&out))
}

fn load_json_map(path: &Path) -> Result<HashMap<String, String>, String> {
    let raw = fs::read_to_string(path).map_err(|e| format!("read error: {e}"))?;
    serde_json::from_str(&raw).map_err(|e| format!("json parse error: {e}"))
}

fn builtin_en_us() -> HashMap<String, String> {
    let entries = [
        (
            "command.coins.drop.dropping",
            "Dropping {amount} coins in a radius of {radius} around {target}.",
        ),
        (
            "command.coins.drop.usage",
            "Drop coins around a player or location. An amount, radius, and the value of each coin can be specified.",
        ),
        (
            "command.coins.reload.perform",
            "Config of <coins>Coins</coins> has been reloaded in {duration}ms.",
        ),
        (
            "command.coins.reload.settings",
            "Use <var>/coins settings</var> to see all active settings.",
        ),
        (
            "command.coins.reload.warnings",
            "<error>Reload complete with {amount} warnings. See console for details.",
        ),
        (
            "command.coins.remove.removed",
            "Removed a total of {amount} coins in the world.",
        ),
        (
            "command.coins.toggle.disabled",
            "When disabled, coins won't drop and withdrawing isn't possible. Picking up existing coins and depositing them will still work.",
        ),
        (
            "command.coins.toggle.toggled",
            "Coins has been globally {type}. Toggle with <var>/coins toggle</var>.",
        ),
        (
            "command.coins.version.current",
            "Version currently installed: {version}",
        ),
        (
            "command.coins.version.latest",
            "<green>This is the latest version available.",
        ),
        (
            "command.disabled_reasons",
            "Plugin <coins>Coins</coins> is disabled for the following reason(s):",
        ),
        (
            "command.invalid_location",
            "<error>Cannot find a location from given input.",
        ),
        (
            "command.invalid_number",
            "<error>Given input for '{type}' is an invalid number.",
        ),
        (
            "command.invalid_player",
            "<error>Cannot find an online player from given input.",
        ),
        (
            "command.invalid_range",
            "<error>Given input for '{type}' must be between {min} and {max}.",
        ),
        (
            "command.no_permission",
            "<error>You do not have access to that command.",
        ),
        (
            "command.withdraw.disabled",
            "<error>Withdrawing coins is disabled on this server.",
        ),
        (
            "command.withdraw.full_inventory",
            "<error>Unable to withdraw coins because your inventory is full.",
        ),
        (
            "command.withdraw.usage",
            "Withdraw money from your balance into physical coins.",
        ),
        (
            "command.withdraw.withdrew",
            "Withdrew {currency}{amount} from balance as a physical coin.",
        ),
        (
            "general.disabled",
            "<error>Coins are disabled in this world.",
        ),
        (
            "page.not_found",
            "<error>No content found for given page.",
        ),
        ("word.amount", "amount"),
        ("word.disabled", "disabled"),
        ("word.enabled", "enabled"),
        ("word.language", "language"),
        ("word.outdated", "outdated"),
        ("word.page", "page"),
        ("word.player", "player"),
        ("word.radius", "radius"),
        ("word.settings", "settings"),
        ("word.value", "value"),
        ("word.version", "version"),
        ("word.world", "world"),
    ];
    entries
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}
