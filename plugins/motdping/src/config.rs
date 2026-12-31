//! 1:1 MiniMOTD 2.2.4 HOCON configuration loader (`main.conf`, `plugin_settings.conf`,
//! `extra-configs/*.conf`, and `icons/`).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use soulshale_plugin::Text;

use crate::hocon::{self, HoconObject, HoconValue};
use crate::icons::{CompiledIcon, IconCache};
use crate::render::CompiledMotd;

/// Default `main.conf` matching MiniMOTD 2.2.4 byte-for-byte in schema.
pub const DEFAULT_MAIN_CONF: &str = r#"# MiniMOTD Main Configuration

# The list of MOTDs to display
#
#  - Supported placeholders: <online_players>, <max_players>
#  - Putting more than one will cause one to be randomly chosen each refresh
motds=[
    {
        line1="<rainbow>MiniMOTD Default"
        line2="MiniMessage <gradient:blue:red>Gradients"
        # Set the icon to use with this MOTD
        #   Either use 'random' to randomly choose an icon, or use the name
        #   of a file in the icons folder (excluding the '.png' extension)
        #     ex: icon="myIconFile"
        icon=random
    },
    {
        line1="<blue>Another <bold><red>MOTD"
        line2="<italic><underlined><gradient:red:green>much wow"
        icon=random
    }
]
# Enable MOTD-related features
motd-enabled=true
# Enable server list icon related features
icon-enabled=true
player-count-settings {
    # Enable modification of the max player count
    max-players-enabled=true
    # Changes the Max Players value
    max-players=69
    # Setting this to true will disable the hover text showing online player usernames
    disable-player-list-hover=false
    # Setting this to true will disable the player list hover (same as 'disable-player-list-hover'),
    # but will also cause the player count to appear as '???'
    hide-player-count=false
    # Settings for the fake player count feature
    fake-players {
        # Enable fake player count feature
        fake-players-enabled=false
        # Modes: add, constant, minimum, random, percent
        fake-players="25%"
    }
    # Changes the Max Players to be X more than the online players
    just-x-more-settings {
        # Enable this feature
        just-x-more-enabled=false
        x-value=3
    }
    # Should the displayed online player count be allowed to exceed the displayed maximum player count?
    allow-exceeding-maximum=false
    # The list of server names that affect player counts/listing.
    servers=[]
}
"#;

/// Default `plugin_settings.conf` matching MiniMOTD 2.2.4.
pub const DEFAULT_PLUGIN_SETTINGS_CONF: &str = r#"# MiniMOTD Plugin Configuration

update-checker=false
proxy-settings {
    virtual-host-configs {}
    virtual-host-test-mode=false
}
"#;

/// A single raw MOTD entry from `motds = [ ... ]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MotdEntry {
    pub line1: String,
    pub line2: String,
    pub icon: Option<String>,
}

/// Fake player count calculation mode (`player-count-settings.fake-players.fake-players`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FakePlayersMode {
    /// Add a fixed integer count (e.g. `"3"` or `3`).
    Add(i32),
    /// Show a constant player count (e.g. `"=42"`).
    Constant(i32),
    /// Show at least this many players (e.g. `"7+"`).
    Minimum(i32),
    /// Add a random integer in `[min, max]` inclusive (e.g. `"3:6"`).
    Random(i32, i32),
    /// Inflate online players by `pct` percent, rounding up (e.g. `"25%"`).
    Percent(f64),
}

impl Default for FakePlayersMode {
    fn default() -> Self {
        Self::Percent(25.0)
    }
}

impl FakePlayersMode {
    /// Parses a MiniMOTD `fake-players` HOCON value (string or integer).
    pub fn parse_value(val: &HoconValue) -> Result<Self, String> {
        match val {
            HoconValue::Int(n) => {
                let clamped = (*n).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
                Ok(Self::Add(clamped))
            }
            HoconValue::Float(f) if f.is_finite() => Ok(Self::Add(*f as i32)),
            HoconValue::String(s) => Self::parse_str(s),
            other => Err(format!("unsupported fake-players value: {other:?}")),
        }
    }

    /// Parses a MiniMOTD `fake-players` string expression.
    pub fn parse_str(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("fake-players expression is empty".to_owned());
        }
        if let Some(rest) = s.strip_prefix('=') {
            let n = rest
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid constant fake-players value '{s}'"))?;
            return Ok(Self::Constant(n));
        }
        if let Some(rest) = s.strip_suffix('+') {
            let n = rest
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid minimum fake-players value '{s}'"))?;
            return Ok(Self::Minimum(n));
        }
        if let Some(rest) = s.strip_suffix('%') {
            let pct = rest
                .trim()
                .parse::<f64>()
                .map_err(|_| format!("invalid percent fake-players value '{s}'"))?;
            if !pct.is_finite() {
                return Err(format!("non-finite percent fake-players value '{s}'"));
            }
            return Ok(Self::Percent(pct));
        }
        if let Some((a, b)) = s.split_once(':') {
            let low = a
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid random range start in '{s}'"))?;
            let high = b
                .trim()
                .parse::<i32>()
                .map_err(|_| format!("invalid random range end in '{s}'"))?;
            return Ok(Self::Random(low, high));
        }
        let delta = s
            .parse::<i32>()
            .map_err(|_| format!("invalid add fake-players value '{s}'"))?;
        Ok(Self::Add(delta))
    }
}

/// `player-count-settings.fake-players` section.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FakePlayersSettings {
    pub enabled: bool,
    pub mode: FakePlayersMode,
}

/// `player-count-settings.just-x-more-settings` section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JustXMoreSettings {
    pub enabled: bool,
    pub x_value: i32,
}

impl Default for JustXMoreSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            x_value: 3,
        }
    }
}

/// `player-count-settings` section.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerCountSettings {
    pub max_players_enabled: bool,
    pub max_players: i32,
    pub disable_player_list_hover: bool,
    pub hide_player_count: bool,
    pub allow_exceeding_maximum: bool,
    pub fake_players: FakePlayersSettings,
    pub just_x_more_settings: JustXMoreSettings,
    pub servers: Vec<String>,
}

impl Default for PlayerCountSettings {
    fn default() -> Self {
        Self {
            max_players_enabled: true,
            max_players: 69,
            disable_player_list_hover: false,
            hide_player_count: false,
            allow_exceeding_maximum: false,
            fake_players: FakePlayersSettings::default(),
            just_x_more_settings: JustXMoreSettings::default(),
            servers: Vec::new(),
        }
    }
}

/// Full parsed `main.conf` (or `extra-configs/<name>.conf`).
#[derive(Clone, Debug, PartialEq)]
pub struct MainConfig {
    pub motds: Vec<MotdEntry>,
    pub motd_enabled: bool,
    pub icon_enabled: bool,
    pub player_count_settings: PlayerCountSettings,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            motds: vec![
                MotdEntry {
                    line1: "<rainbow>MiniMOTD Default".to_owned(),
                    line2: "MiniMessage <gradient:blue:red>Gradients".to_owned(),
                    icon: Some("random".to_owned()),
                },
                MotdEntry {
                    line1: "<blue>Another <bold><red>MOTD".to_owned(),
                    line2: "<italic><underlined><gradient:red:green>much wow".to_owned(),
                    icon: Some("random".to_owned()),
                },
            ],
            motd_enabled: true,
            icon_enabled: true,
            player_count_settings: PlayerCountSettings::default(),
        }
    }
}

impl MainConfig {
    /// Parses a MiniMOTD `main.conf` HOCON document.
    pub fn parse_hocon(raw: &str) -> Result<(Self, Vec<String>), String> {
        let root = hocon::parse_document(raw).map_err(|e| e.to_string())?;
        Ok(Self::from_hocon_object(&root))
    }

    fn from_hocon_object(root: &HoconObject) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut cfg = Self::default();

        if let Some(enabled) = root.get_bool("motd-enabled") {
            cfg.motd_enabled = enabled;
        }
        if let Some(enabled) = root.get_bool("icon-enabled") {
            cfg.icon_enabled = enabled;
        }

        if let Some(arr) = root.get_array("motds") {
            let mut parsed = Vec::with_capacity(arr.len());
            for (idx, item) in arr.iter().enumerate() {
                let Some(obj) = item.as_object() else {
                    warnings.push(format!("motds[{idx}] is not an object; skipped"));
                    continue;
                };
                let line1 = obj.get_string("line1").unwrap_or_default();
                let line2 = obj.get_string("line2").unwrap_or_default();
                let icon = obj
                    .get_string("icon")
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
                parsed.push(MotdEntry { line1, line2, icon });
            }
            cfg.motds = parsed;
        }

        if let Some(pcs) = root.get_object("player-count-settings") {
            if let Some(v) = pcs.get_bool("max-players-enabled") {
                cfg.player_count_settings.max_players_enabled = v;
            }
            if let Some(v) = pcs.get_i32("max-players") {
                cfg.player_count_settings.max_players = v;
            }
            if let Some(v) = pcs.get_bool("disable-player-list-hover") {
                cfg.player_count_settings.disable_player_list_hover = v;
            }
            if let Some(v) = pcs.get_bool("hide-player-count") {
                cfg.player_count_settings.hide_player_count = v;
            }
            if let Some(v) = pcs.get_bool("allow-exceeding-maximum") {
                cfg.player_count_settings.allow_exceeding_maximum = v;
            }

            if let Some(fp) = pcs.get_object("fake-players") {
                if let Some(v) = fp
                    .get_bool("fake-players-enabled")
                    .or_else(|| fp.get_bool("enabled"))
                {
                    cfg.player_count_settings.fake_players.enabled = v;
                }
                if let Some(val) = fp.get("fake-players") {
                    match FakePlayersMode::parse_value(val) {
                        Ok(mode) => cfg.player_count_settings.fake_players.mode = mode,
                        Err(err) => warnings.push(err),
                    }
                }
            }

            if let Some(jxm) = pcs.get_object("just-x-more-settings") {
                if let Some(v) = jxm
                    .get_bool("just-x-more-enabled")
                    .or_else(|| jxm.get_bool("enabled"))
                {
                    cfg.player_count_settings.just_x_more_settings.enabled = v;
                }
                if let Some(v) = jxm.get_i32("x-value") {
                    cfg.player_count_settings.just_x_more_settings.x_value = v;
                }
            }

            if let Some(servers) = pcs.get_array("servers") {
                cfg.player_count_settings.servers = servers
                    .iter()
                    .filter_map(HoconValue::to_string_lossy)
                    .collect();
            }
        }

        (cfg, warnings)
    }
}

/// `proxy-settings` section inside `plugin_settings.conf`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxySettings {
    /// Ordered `(host_pattern, config_name)` entries preserving declaration order.
    pub virtual_host_configs: Vec<(String, String)>,
    pub virtual_host_test_mode: bool,
}

/// Full parsed `plugin_settings.conf`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginSettings {
    pub update_checker: bool,
    pub proxy_settings: ProxySettings,
}

impl Default for PluginSettings {
    fn default() -> Self {
        Self {
            update_checker: true,
            proxy_settings: ProxySettings::default(),
        }
    }
}

impl PluginSettings {
    /// Parses a MiniMOTD `plugin_settings.conf` HOCON document.
    pub fn parse_hocon(raw: &str) -> Result<Self, String> {
        let root = hocon::parse_document(raw).map_err(|e| e.to_string())?;
        let mut settings = Self::default();
        if let Some(v) = root.get_bool("update-checker") {
            settings.update_checker = v;
        }
        if let Some(proxy) = root.get_object("proxy-settings") {
            if let Some(v) = proxy.get_bool("virtual-host-test-mode") {
                settings.proxy_settings.virtual_host_test_mode = v;
            }
            if let Some(vh) = proxy.get_object("virtual-host-configs") {
                let mut pairs = Vec::with_capacity(vh.entries().len());
                for (host, val) in vh.entries() {
                    if let Some(cfg_name) = val.to_string_lossy() {
                        pairs.push((host.to_ascii_lowercase(), cfg_name.trim().to_owned()));
                    }
                }
                settings.proxy_settings.virtual_host_configs = pairs;
            }
        }
        Ok(settings)
    }
}

/// Pre-compiled MOTD entry paired with its pre-resolved icon reference.
#[derive(Clone, Debug)]
pub struct CompiledEntry {
    pub motd: CompiledMotd,
    pub icon: CompiledIcon,
}

/// Pre-compiled config ready for zero-allocation hot ping serving.
#[derive(Clone, Debug)]
pub struct CompiledConfig {
    pub raw: MainConfig,
    pub entries: Vec<CompiledEntry>,
}

impl CompiledConfig {
    /// Compiles `raw` against `icons`, recording warnings for any missing named icons.
    #[must_use]
    pub fn compile(raw: MainConfig, icons: &IconCache, warnings: &mut Vec<String>) -> Self {
        let mut entries = Vec::with_capacity(raw.motds.len());
        for (idx, entry) in raw.motds.iter().enumerate() {
            let compiled_icon = match entry.icon.as_deref() {
                None => CompiledIcon::None,
                Some(name) if name.eq_ignore_ascii_case("random") => CompiledIcon::Random,
                Some(name) => match icons.index_of(name) {
                    Some(icon_idx) => CompiledIcon::Fixed(icon_idx),
                    None => {
                        if raw.icon_enabled {
                            warnings.push(format!(
                                "motds[{idx}] references missing icon '{name}' in icons/"
                            ));
                        }
                        CompiledIcon::None
                    }
                },
            };
            entries.push(CompiledEntry {
                motd: CompiledMotd::compile(entry.line1.clone(), entry.line2.clone()),
                icon: compiled_icon,
            });
        }
        Self { raw, entries }
    }
}

/// Complete immutable runtime state swapped atomically on `/minimotd reload`.
#[derive(Clone, Debug)]
pub struct MotdState {
    /// Active configuration directory (`../MiniMOTD` or plugin `data_dir`).
    pub config_dir: PathBuf,
    /// Primary compiled config (`main.conf`).
    pub main: CompiledConfig,
    /// Extra virtual-host configs loaded from `extra-configs/<name>.conf`.
    pub extra_configs: HashMap<String, CompiledConfig>,
    /// Plugin settings (`plugin_settings.conf`).
    pub plugin_settings: PluginSettings,
    /// Pre-encoded 64x64 PNG favicon cache.
    pub icons: IconCache,
    /// Pre-allocated empty JSON sample array (`"[]"`) for zero-alloc hover hiding.
    pub empty_sample: Text,
    /// Non-fatal warnings encountered during load/reload.
    pub warnings: Vec<String>,
}

impl MotdState {
    /// Resolves the active config directory: prefers sibling `../MiniMOTD` when present,
    /// otherwise falls back to `data_dir`.
    #[must_use]
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(plugins_dir) = data_dir.parent() {
            let sibling = plugins_dir.join("MiniMOTD");
            if sibling.join("main.conf").is_file()
                || sibling.join("plugin_settings.conf").is_file()
                || sibling.join("icons").is_dir()
            {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads config & icons from disk, seeding defaults in `data_dir` only when no existing
    /// config directory is found.
    #[must_use]
    pub fn load_from_disk(data_dir: &Path) -> Self {
        let config_dir = Self::resolve_config_dir(data_dir);
        let is_fallback_own_dir = config_dir == data_dir;
        if is_fallback_own_dir {
            let _ = fs::create_dir_all(&config_dir);
            let _ = fs::create_dir_all(config_dir.join("icons"));
            let main_path = config_dir.join("main.conf");
            if !main_path.exists() {
                let _ = fs::write(&main_path, DEFAULT_MAIN_CONF);
            }
            let settings_path = config_dir.join("plugin_settings.conf");
            if !settings_path.exists() {
                let _ = fs::write(&settings_path, DEFAULT_PLUGIN_SETTINGS_CONF);
            }
        }
        Self::load_readonly(&config_dir)
    }

    /// Loads `main.conf`, `plugin_settings.conf`, `extra-configs/*.conf`, and `icons/*.png`
    /// from `config_dir` without creating or modifying any files on disk.
    #[must_use]
    pub fn load_readonly(config_dir: &Path) -> Self {
        let mut warnings = Vec::new();

        let icons = IconCache::load_from_dir(&config_dir.join("icons"));
        warnings.extend(icons.warnings.iter().cloned());

        let main_path = config_dir.join("main.conf");
        let main_raw = match fs::read_to_string(&main_path) {
            Ok(text) => match MainConfig::parse_hocon(&text) {
                Ok((cfg, mut cfg_warns)) => {
                    warnings.append(&mut cfg_warns);
                    cfg
                }
                Err(err) => {
                    warnings.push(format!(
                        "failed to parse {}: {err}; using defaults",
                        main_path.display()
                    ));
                    MainConfig::default()
                }
            },
            Err(_) => {
                warnings.push(format!(
                    "{} not found; using built-in defaults",
                    main_path.display()
                ));
                MainConfig::default()
            }
        };

        let settings_path = config_dir.join("plugin_settings.conf");
        let plugin_settings = match fs::read_to_string(&settings_path) {
            Ok(text) => match PluginSettings::parse_hocon(&text) {
                Ok(s) => s,
                Err(err) => {
                    warnings.push(format!(
                        "failed to parse {}: {err}; using defaults",
                        settings_path.display()
                    ));
                    PluginSettings::default()
                }
            },
            Err(_) => PluginSettings::default(),
        };

        let main = CompiledConfig::compile(main_raw, &icons, &mut warnings);

        let mut extra_configs = HashMap::new();
        let extra_dir = config_dir.join("extra-configs");
        if extra_dir.is_dir() {
            for (_, cfg_name) in &plugin_settings.proxy_settings.virtual_host_configs {
                if cfg_name.eq_ignore_ascii_case("default") || extra_configs.contains_key(cfg_name) {
                    continue;
                }
                if cfg_name.is_empty()
                    || cfg_name.contains('/')
                    || cfg_name.contains('\\')
                    || cfg_name.contains("..")
                    || cfg_name.contains('\0')
                {
                    warnings.push(format!("rejected unsafe extra-config name '{cfg_name}'"));
                    continue;
                }
                let path = extra_dir.join(format!("{cfg_name}.conf"));
                if let Ok(text) = fs::read_to_string(&path) {
                    match MainConfig::parse_hocon(&text) {
                        Ok((cfg, mut cfg_warns)) => {
                            warnings.append(&mut cfg_warns);
                            let compiled = CompiledConfig::compile(cfg, &icons, &mut warnings);
                            extra_configs.insert(cfg_name.clone(), compiled);
                        }
                        Err(err) => {
                            warnings.push(format!("failed to parse {}: {err}", path.display()));
                        }
                    }
                }
            }
        }

        Self {
            config_dir: config_dir.to_path_buf(),
            main,
            extra_configs,
            plugin_settings,
            icons,
            empty_sample: Text::json("[]"),
            warnings,
        }
    }

    /// Selects the active [`CompiledConfig`] for an incoming virtual host (`hostname:port`).
    /// Performs zero allocations when `virtual-host-configs` is empty (standard backend server).
    #[inline]
    #[must_use]
    pub fn config_for_host(&self, hostname: &str) -> &CompiledConfig {
        let vh = &self.plugin_settings.proxy_settings.virtual_host_configs;
        if vh.is_empty() || self.extra_configs.is_empty() {
            return &self.main;
        }

        // Exact matches take priority over wildcard patterns (MiniMOTD 2.2.4 semantics).
        for (pattern, cfg_name) in vh {
            if !pattern.contains('*') && pattern.eq_ignore_ascii_case(hostname) {
                return self.lookup_named_config(cfg_name);
            }
        }
        for (pattern, cfg_name) in vh {
            if pattern.contains('*') && wildcard_match_ascii_ci(pattern, hostname) {
                return self.lookup_named_config(cfg_name);
            }
        }
        &self.main
    }

    fn lookup_named_config(&self, cfg_name: &str) -> &CompiledConfig {
        if cfg_name.eq_ignore_ascii_case("default") {
            return &self.main;
        }
        self.extra_configs.get(cfg_name).unwrap_or(&self.main)
    }
}

/// Zero-allocation ASCII case-insensitive `*` wildcard matcher (e.g. `*.example.com:25565`).
#[must_use]
pub fn wildcard_match_ascii_ci(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_p: Option<usize> = None;
    let mut star_t = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] != b'*' && p[pi].eq_ignore_ascii_case(&t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fake_players_expressions_and_integers() {
        assert_eq!(FakePlayersMode::parse_str("3"), Ok(FakePlayersMode::Add(3)));
        assert_eq!(
            FakePlayersMode::parse_str("=42"),
            Ok(FakePlayersMode::Constant(42))
        );
        assert_eq!(
            FakePlayersMode::parse_str("7+"),
            Ok(FakePlayersMode::Minimum(7))
        );
        assert_eq!(
            FakePlayersMode::parse_str("3:6"),
            Ok(FakePlayersMode::Random(3, 6))
        );
        assert_eq!(
            FakePlayersMode::parse_str("25%"),
            Ok(FakePlayersMode::Percent(25.0))
        );
        assert_eq!(
            FakePlayersMode::parse_value(&HoconValue::Int(12)),
            Ok(FakePlayersMode::Add(12))
        );
        assert!(FakePlayersMode::parse_str("not-a-mode").is_err());
    }

    #[test]
    fn wildcard_matching_works() {
        assert!(wildcard_match_ascii_ci(
            "*.mydomain.com:25565",
            "play.MYDOMAIN.com:25565"
        ));
        assert!(!wildcard_match_ascii_ci(
            "*.mydomain.com:25565",
            "play.other.com:25565"
        ));
        assert!(wildcard_match_ascii_ci("a*b*c", "axxxbyyyc"));
    }

    #[test]
    fn parses_real_minimotd_configs_readonly() {
        let real_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\MiniMOTD");
        if !real_dir.is_dir() {
            return;
        }
        let state = MotdState::load_readonly(real_dir);
        assert!(
            state.warnings.is_empty(),
            "unexpected warnings on real MiniMOTD dir: {:?}",
            state.warnings
        );
        assert!(state.main.raw.motd_enabled);
        assert!(!state.main.raw.icon_enabled);
        assert_eq!(state.main.raw.motds.len(), 1);
        assert_eq!(
            state.main.raw.motds[0].line1,
            "          <gradient:#302736:#ee9ab0><bold>Kagami Toki & Toka</bold></gradient> <color:#d95276>[1.21.x-26.x]</color>"
        );
        assert_eq!(
            state.main.raw.motds[0].line2,
            " <color:#ffd0d1>Chào mừng đến với thế giới của Toki và Toka BEOS!</color> <white>Chúc Toka chơi vui vẻ!</white>"
        );
        assert_eq!(state.main.raw.motds[0].icon.as_deref(), Some("server-icon"));

        let pcs = &state.main.raw.player_count_settings;
        assert!(pcs.max_players_enabled);
        assert_eq!(pcs.max_players, 99);
        assert!(pcs.disable_player_list_hover);
        assert!(!pcs.hide_player_count);
        assert!(!pcs.allow_exceeding_maximum);
        assert!(!pcs.fake_players.enabled);
        assert_eq!(pcs.fake_players.mode, FakePlayersMode::Percent(25.0));
        assert!(pcs.just_x_more_settings.enabled);
        assert_eq!(pcs.just_x_more_settings.x_value, 3);
        assert!(pcs.servers.is_empty());

        // Toka BEOS MOTD has no dynamic placeholders -> pre-compiled zero-alloc static_text
        assert!(state.main.entries[0].motd.static_text.is_some());

        // plugin_settings.conf checks
        assert!(state.plugin_settings.update_checker);
        assert!(!state.plugin_settings.proxy_settings.virtual_host_test_mode);
        assert_eq!(
            state.plugin_settings.proxy_settings.virtual_host_configs.len(),
            3
        );
        assert_eq!(
            state.plugin_settings.proxy_settings.virtual_host_configs[0],
            ("minigames.example.com:25565".to_owned(), "default".to_owned())
        );
        assert_eq!(
            state.plugin_settings.proxy_settings.virtual_host_configs[1],
            ("skyblock.example.com:25565".to_owned(), "skyblock".to_owned())
        );
        assert_eq!(
            state.plugin_settings.proxy_settings.virtual_host_configs[2],
            ("survival.example.com:25565".to_owned(), "survival".to_owned())
        );
    }
}
