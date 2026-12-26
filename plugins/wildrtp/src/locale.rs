//! BetterRTP `lang/*.yml` message catalog, placeholder substitution, and time formatter.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_yaml::Value;
use soulshale_plugin::Text;

use crate::config::TimeFormatConfig;

/// Embedded fallback English locale matching `BetterRTP/lang/en.yml`.
const DEFAULT_EN_YML: &str = r#"
Messages:
  Prefix: '&7[&6BetterRTP&7] '
  Success:
    Paid: '&aYou have been tp''d to&7 x=%x% y=%y% z=%z% for &c$%price%&7!'
    Bypass: '&aYou have been tp''d to&7 x=%x% y=%y% z=%z%'
    Loading: '&aSafe spot located! &7Loading chunks...'
    Teleport: '&aTeleporting... &fplease wait while we find a safe location!'
  Failed:
    Price: '&cCould not rtp because of insufficent funds! &7You must have atleast $%price% &7to rtp!'
    NotSafe: '&cCould not find safe spot within %attempts% attempts! &7You were not RTP''d!'
    Hunger: '&cCould not rtp because you are... &7too hungry&c, eat something fella!'
  Other:
    Success: '&a%player% has been tp''d to&7 x=%x% y=%y% z=%z%'
    NotSafe: '&cCould not find safe spot within %attempts% attempts! &7%player% was not rtp''d!'
    Biome: '&cSeems like the biome&7 %biome%&c does not exist! &7Try using the tab list!'
  Reload: '&eConfig reloaded successfully!'
  NoPermission:
    Basic: '&cSorry! &7You don''t have permission to use this command! &8Permission: %permission%'
    World: '&cSorry! &7You are not allowed rtp in the %world% world! &8Permission: %permission%'
  DisabledWorld: '&cDisabled World %world%! &7Could not RTP!'
  Cooldown: '&cSorry! &7You can''t rtp for another &c%time%&7!'
  Locked: '&cSorry! &7You''ve used up all your RTP''s!'
  Invalid: '&cInvalid argument. Try ''/%command% help'''
  NotOnline: '&cThe player &7%player% &cis not online!'
  Delay: '&aTeleporting in &f%time% &aseconds! Don''t move!'
  Moved: '&cYou have moved! &7RTP was cancelled!'
  NotExist: '&cLooks like the world &7%world% &cdoesn''t exist!'
  Already: '&cWhoops! &7Looks like you are already rtp''ing, have some patience!'
  Sign: '&7Command sign has been created! &7Command is... ''&f/rtp %command%&7'''
  Edit:
    Error: '&cError! &7Invalid input provided!'
    Set: '&bSuccess! &7%type% set to %value%'
    Remove: '&cRemoved! &7You removed the Custom World %world%'
Help:
  Prefix: '&e&m-----&6&l BetterRTP &8| Help &e&m-----'
  Main: ' &7- &e/%command% &7- Randomly teleports you!'
  Biome: ' &7- &e/%command% biome <biome1, biome2...> &7- Randomly teleport withing these biomes'
  Edit: ' &7- &e/%command% edit <default/world> [args...] &7- Edit some plugin settings'
  Help: ' &7- &e/%command% help &7- Shows help list'
  Info: ' &7- &e/%command% info [world/particles/shapes/potion_effects] &7- View specific information about plugin parameters'
  Player: ' &7- &e/%command% player <player> [world] [biome1, biome2...] &7- Randomly teleport another player'
  Reload: ' &7- &e/%command% reload &7- Reloads the plugin'
  Settings: ' &7- &e/%command% settings &7- Pull up a gui and edit some settings'
  Test: ' &7- &e/%command% test &7- Test out plugin effects after a teleport without moving'
  Version: ' &7- &e/%command% version &7- View currently running version'
  World: ' &7- &e/%command% world <world> [biome1, biome2...] &7- Randomly teleport in another world'
  Location: ' &7- &e/%command% location <location_name> &7- Rtp using a specific location'
Usage:
  Player: '&cUsage&7: /%command% player <player> [world] [biome1, biome2]'
  World: '&cUsage&7: /%command% world <world> [biome1, biome2...]'
  Biome: '&cUsage&7: /%command% biome <biome1, biome2...>'
  Location: '&cUsage&7: /%command% location <location_name>'
  Edit:
    Base: '&cUsage&7: /%command% edit <default/world> [args...]'
    Default: '&cUsage&7: /%command% edit default <max/min/useworldborder/center> <value>'
    World: '&cUsage&7: /%command% edit customworld <world> <max/min/useworldborder/center> <value>'
    PermissionGroup: '&cUsage&7: /%command% edit permission_group <group> <world> <max/min/useworldborder/center> <value>'
    Location: '&cUsage&7: /%command% edit location <location_name> <max/min/useworldborder/center> <value>'
    Worldtype: '&cUsage&7: /%command% edit world_type <world> <NETHER/NORMAL>'
    Override: '&cUsage&7: /%command% edit override <world> <world_to>'
    BlacklistedBlocks: '&cUsage&7: /%command% edit blacklistedblocks <add/remove> <block_id>'
"#;

/// Loaded BetterRTP localization registry.
#[derive(Clone, Debug)]
pub struct LocaleRegistry {
    language_file: String,
    messages: BTreeMap<String, String>,
}

impl LocaleRegistry {
    /// Loads `lang/<language_file>` from `primary_dir`, falling back to `fallback_dir`, then
    /// `lang/en.yml`, then embedded English defaults.
    pub fn load(primary_dir: &Path, fallback_dir: &Path, language_file: &str) -> Self {
        let mut messages = BTreeMap::new();
        if let Ok(default_val) = serde_yaml::from_str::<Value>(DEFAULT_EN_YML) {
            flatten_yaml("", &default_val, &mut messages);
        }

        let file_name = if language_file.ends_with(".yml") {
            language_file.to_owned()
        } else {
            format!("{language_file}.yml")
        };

        let candidates = [
            primary_dir.join("lang").join(&file_name),
            fallback_dir.join("lang").join(&file_name),
            primary_dir.join("lang").join("en.yml"),
            fallback_dir.join("lang").join("en.yml"),
        ];

        let mut loaded_name = file_name;
        for candidate in &candidates {
            if candidate.is_file()
                && let Ok(raw) = fs::read_to_string(candidate)
                && let Ok(val) = serde_yaml::from_str::<Value>(&raw)
            {
                flatten_yaml("", &val, &mut messages);
                if let Some(fname) = candidate.file_name().and_then(|s| s.to_str()) {
                    loaded_name = fname.to_owned();
                }
                break;
            }
        }

        Self {
            language_file: loaded_name,
            messages,
        }
    }

    /// Returns the active language file name (e.g. `en.yml`).
    pub fn language_file(&self) -> &str {
        &self.language_file
    }

    /// Returns the raw template string for `key` (dot-separated, e.g. `Messages.Reload`).
    pub fn raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.messages.get(key).map(String::as_str).unwrap_or(key)
    }

    /// Returns the configured prefix (`Messages.Prefix`).
    pub fn prefix(&self) -> &str {
        self.messages
            .get("Messages.Prefix")
            .map(String::as_str)
            .unwrap_or("&7[&6BetterRTP&7] ")
    }

    /// Formats a message with placeholders WITHOUT prepending prefix.
    pub fn format_raw(&self, key: &str, vars: &[(&str, &str)]) -> String {
        substitute(self.raw(key), vars)
    }

    /// Formats a message with prefix and renders legacy `&` codes into a Soulshale [`Text`].
    pub fn prefixed_text(&self, key: &str, vars: &[(&str, &str)]) -> Text {
        let body = self.format_raw(key, vars);
        let full = format!("{}{}", self.prefix(), body);
        Text::legacy(&full)
    }

    /// Formats a message WITHOUT prefix and renders legacy `&` codes into a Soulshale [`Text`].
    pub fn plain_legacy_text(&self, key: &str, vars: &[(&str, &str)]) -> Text {
        Text::legacy(&self.format_raw(key, vars))
    }

    /// Returns total loaded message entries.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// Returns `true` if the catalog has no entries.
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// Replaces `%key%` placeholders in `template` using `vars`.
pub fn substitute(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (k, v) in vars {
        let needle = if k.starts_with('%') && k.ends_with('%') {
            (*k).to_owned()
        } else {
            format!("%{k}%")
        };
        out = out.replace(&needle, v);
    }
    out
}

/// Formats a cooldown duration in seconds according to `placeholders.yml` `Config.TimeFormat`.
pub fn format_duration(seconds: i64, fmt: &TimeFormatConfig) -> String {
    if seconds < 0 {
        return fmt.infinite.clone();
    }
    if seconds == 0 {
        return fmt.zero_all.clone();
    }
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let secs = seconds % 60;

    let mut parts = Vec::new();
    if days > 0 {
        parts.push(fmt.days.replace("{0}", &days.to_string()));
    }
    if hours > 0 {
        parts.push(fmt.hours.replace("{0}", &hours.to_string()));
    }
    if minutes > 0 {
        parts.push(fmt.minutes.replace("{0}", &minutes.to_string()));
    }
    if secs > 0 || parts.is_empty() {
        parts.push(fmt.seconds.replace("{0}", &secs.to_string()));
    }

    match parts.len() {
        0 => fmt.zero_all.clone(),
        1 => parts.remove(0),
        2 => format!("{}{}{}", parts[0], fmt.separator_last, parts[1]),
        n => {
            let head = parts[..n - 1].join(&fmt.separator_middle);
            format!("{}{}{}", head, fmt.separator_last, parts[n - 1])
        }
    }
}

fn flatten_yaml(prefix: &str, val: &Value, out: &mut BTreeMap<String, String>) {
    match val {
        Value::Mapping(map) => {
            for (k, v) in map {
                let Some(key) = k.as_str() else { continue };
                let full = if prefix.is_empty() {
                    key.to_owned()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_yaml(&full, v, out);
            }
        }
        Value::String(s) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), s.clone());
        }
        Value::Number(n) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), n.to_string());
        }
        Value::Bool(b) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), b.to_string());
        }
        _ => {}
    }
}
