//! Direct YAML reader for SkinsRestorer 15.12.7 `config.yml` (with fallback to `data_dir()/config.yml`).

use std::path::{Path, PathBuf};

use rand::Rng as _;
use serde::Deserialize;

/// Full runtime configuration loaded from `../SkinsRestorer/config.yml` or `data_dir()/config.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkinBridgeConfig {
    /// Path the config was loaded from (if any file existed).
    pub source_path: Option<PathBuf>,
    /// Locale code for messages.
    pub locale: String,
    /// Disables the `[SkinsRestorer]` prefix when true.
    pub disable_prefix: bool,

    // --- Commands ---
    /// Equivalent to `commands.forceDefaultPermissions` (and legacy `skinWithoutPerm`).
    pub skin_without_perm: bool,
    /// Cooldown in seconds between successful `/skin` changes (`0` = disabled).
    pub skin_change_cooldown_secs: u64,
    /// Cooldown in seconds after a `/skin` fetch error (`0` = disabled).
    pub skin_error_cooldown_secs: u64,
    /// Cooldown in seconds between `/skull` requests.
    pub skull_get_cooldown_secs: u64,
    /// Cooldown in seconds after a `/skull` error.
    pub skull_error_cooldown_secs: u64,
    /// URL host restriction settings.
    pub restrict_skin_urls: UrlRestrictionConfig,
    /// Disabled skin names list.
    pub disabled_skins: DisabledSkinsConfig,
    /// Whether per-skin permissions (`skinsrestorer.skin.<name>`) are enforced.
    pub per_skin_permissions: bool,
    /// Consent phrase required by SkinsRestorer for per-skin permissions.
    pub per_skin_permissions_consent: String,
    /// Maximum history entries per player for `/skin undo`.
    pub max_history_length: usize,
    /// Maximum favourite entries per player.
    pub max_favourite_length: usize,
    /// Custom `/skin` help lines.
    pub custom_help_enabled: bool,
    /// Custom help text lines.
    pub custom_help_message: Vec<String>,
    /// Prevents registering `/skin` when true.
    pub disable_skin_command: bool,
    /// Prevents registering `/skull` when true.
    pub disable_skull_command: bool,
    /// Prevents registering `/skins` GUI command when true.
    pub disable_gui_command: bool,
    /// Optionally registers `%skinsrestorer_*%` placeholder alias alongside `%skinbridge_*%`
    /// for servers migrating from legacy Java plugins (default: `false`).
    pub enable_sr_placeholder_alias: bool,

    // --- Storage ---
    /// Default skins configuration.
    pub default_skins: DefaultSkinsConfig,
    /// Disables automatic periodic skin refresh on join (`storage.disallowAutoUpdateSkin`).
    pub disallow_auto_update_skin: bool,
    /// Skin cache expiry in minutes (`0` = always re-fetch).
    pub skin_expires_after_mins: u64,
    /// Mojang UUID cache expiry in minutes (`0` = always re-fetch).
    pub uuid_expires_after_mins: u64,

    // --- Server / Login ---
    /// Reapplies a player's skin after resource pack completion/failure.
    pub resource_pack_fix: bool,
    /// Plays a sound when `/skin` changes a player's skin.
    pub sound_enabled: bool,
    /// Sound event name/volume (e.g. `ENTITY_PLAYER_TELEPORT, 0.7`).
    pub sound_value: String,
    /// Applies stored skins for premium accounts as well.
    pub always_apply_premium: bool,

    // --- API / Advanced ---
    /// Whether MineSkin URL generation API is allowed.
    pub allow_mineskin_api: bool,
    /// Optional MineSkin API key (`None` when unset or placeholder `"key"`).
    pub mineskin_api_key: Option<String>,
    /// Hides generated MineSkin skins from public gallery when true.
    pub mineskin_secret_skins: bool,
    /// HTTP timeout for MineSkin / Mojang requests in seconds.
    pub api_timeout_secs: u64,
    /// Enables recommended skins (`/skin random` and `<random>`).
    pub fetch_recommended_skins: bool,
    /// Batch window for Mojang API requests in seconds.
    pub mojang_batch_window_secs: u64,
    /// Uses Ely.by instead of Mojang for player skins when enabled.
    pub ely_by_enabled: bool,
    /// Skips automatic skin application on player join when true.
    pub disable_on_join_skins: bool,
    /// Disables all external network connections when true.
    pub no_connections: bool,
    /// Debug logging toggle.
    pub debug: bool,
}

/// URL domain whitelist configuration (`commands.restrictSkinUrls`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlRestrictionConfig {
    /// Whether URL domain restriction is active.
    pub enabled: bool,
    /// Allowed URL prefixes (e.g. `https://i.imgur.com`).
    pub list: Vec<String>,
}

/// Disabled skins filter configuration (`commands.disabledSkins`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisabledSkinsConfig {
    /// Whether disabled skins filtering is active.
    pub enabled: bool,
    /// Lowercase skin names blocked from players without `skinsrestorer.bypassdisabled`.
    pub list: Vec<String>,
}

/// Default skins configuration (`storage.defaultSkins`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultSkinsConfig {
    /// Whether default skins are applied to players without a custom skin.
    pub enabled: bool,
    /// Whether default skins also apply to premium accounts.
    pub apply_for_premium: bool,
    /// Whether to select randomly from `list` (when false, always picks first entry).
    pub random: bool,
    /// List of default skin names (may contain `<random>`).
    pub list: Vec<String>,
}

impl Default for SkinBridgeConfig {
    fn default() -> Self {
        Self {
            source_path: None,
            locale: "en".to_owned(),
            disable_prefix: false,
            skin_without_perm: true,
            skin_change_cooldown_secs: 30,
            skin_error_cooldown_secs: 5,
            skull_get_cooldown_secs: 30,
            skull_error_cooldown_secs: 5,
            restrict_skin_urls: UrlRestrictionConfig {
                enabled: false,
                list: vec![
                    "https://i.imgur.com".to_owned(),
                    "http://i.imgur.com".to_owned(),
                    "https://storage.googleapis.com".to_owned(),
                    "http://storage.googleapis.com".to_owned(),
                    "https://cdn.discordapp.com".to_owned(),
                    "http://cdn.discordapp.com".to_owned(),
                    "https://textures.minecraft.net".to_owned(),
                    "http://textures.minecraft.net".to_owned(),
                ],
            },
            disabled_skins: DisabledSkinsConfig {
                enabled: false,
                list: vec!["steve".to_owned(), "owner".to_owned()],
            },
            per_skin_permissions: false,
            per_skin_permissions_consent: String::new(),
            max_history_length: 36,
            max_favourite_length: 180,
            custom_help_enabled: false,
            custom_help_message: Vec::new(),
            disable_skin_command: false,
            disable_skull_command: false,
            disable_gui_command: false,
            enable_sr_placeholder_alias: false,
            default_skins: DefaultSkinsConfig {
                enabled: false,
                apply_for_premium: false,
                random: true,
                list: Vec::new(),
            },
            disallow_auto_update_skin: false,
            skin_expires_after_mins: 15,
            uuid_expires_after_mins: 60,
            resource_pack_fix: true,
            sound_enabled: true,
            sound_value: "ENTITY_PLAYER_TELEPORT, 0.7".to_owned(),
            always_apply_premium: false,
            allow_mineskin_api: true,
            mineskin_api_key: None,
            mineskin_secret_skins: false,
            api_timeout_secs: 15,
            fetch_recommended_skins: true,
            mojang_batch_window_secs: 1,
            ely_by_enabled: false,
            disable_on_join_skins: false,
            no_connections: false,
            debug: false,
        }
    }
}

impl SkinBridgeConfig {
    /// Discovers and loads `../SkinsRestorer/config.yml` relative to `data_dir`, falling back to
    /// `data_dir/config.yml`, or defaults if neither file exists.
    pub fn load_for_data_dir(data_dir: &Path) -> Self {
        let sr_dir = sibling_skinsrestorer_dir(data_dir);
        let sr_cfg = sr_dir.join("config.yml");
        if sr_cfg.is_file() {
            match Self::from_file(&sr_cfg) {
                Ok(cfg) => return cfg,
                Err(e) => {
                    soulshale_plugin::warn!(
                        "skinbridge: failed to parse {}: {e}; trying fallback",
                        sr_cfg.display()
                    );
                }
            }
        }
        let local_cfg = data_dir.join("config.yml");
        if local_cfg.is_file() {
            match Self::from_file(&local_cfg) {
                Ok(cfg) => return cfg,
                Err(e) => {
                    soulshale_plugin::warn!(
                        "skinbridge: failed to parse {}: {e}; using defaults",
                        local_cfg.display()
                    );
                }
            }
        }
        Self::default()
    }

    /// Parses a SkinsRestorer `config.yml` from disk.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let mut cfg = Self::from_yaml_str(&text)?;
        cfg.source_path = Some(path.to_path_buf());
        Ok(cfg)
    }

    /// Parses a SkinsRestorer `config.yml` from a YAML string.
    pub fn from_yaml_str(yaml: &str) -> Result<Self, String> {
        let raw: RawSrConfig =
            serde_yaml::from_str(yaml).map_err(|e| format!("invalid YAML: {e}"))?;
        let mut cfg = Self::default();

        if let Some(m) = raw.messages {
            if let Some(v) = m.locale {
                cfg.locale = v;
            }
            if let Some(v) = m.disable_prefix {
                cfg.disable_prefix = v;
            }
        }

        if let Some(c) = raw.commands {
            if let Some(v) = c.force_default_permissions.or(c.skin_without_perm) {
                cfg.skin_without_perm = v;
            }
            if let Some(v) = c.skin_change_cooldown {
                cfg.skin_change_cooldown_secs = v;
            }
            if let Some(v) = c.skin_error_cooldown {
                cfg.skin_error_cooldown_secs = v;
            }
            if let Some(v) = c.skull_get_cooldown {
                cfg.skull_get_cooldown_secs = v;
            }
            if let Some(v) = c.skull_error_cooldown {
                cfg.skull_error_cooldown_secs = v;
            }
            if let Some(r) = c.restrict_skin_urls {
                if let Some(v) = r.enabled {
                    cfg.restrict_skin_urls.enabled = v;
                }
                if let Some(list) = r.list {
                    cfg.restrict_skin_urls.list = list;
                }
            }
            if let Some(d) = c.disabled_skins {
                if let Some(v) = d.enabled {
                    cfg.disabled_skins.enabled = v;
                }
                if let Some(list) = d.list {
                    cfg.disabled_skins.list = list
                        .into_iter()
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                }
            }
            if let Some(v) = c.per_skin_permissions {
                cfg.per_skin_permissions = v;
            }
            if let Some(v) = c.per_skin_permissions_consent {
                cfg.per_skin_permissions_consent = v;
            }
            if let Some(v) = c.max_history_length {
                cfg.max_history_length = v;
            }
            if let Some(v) = c.max_favourite_length {
                cfg.max_favourite_length = v;
            }
            if let Some(ch) = c.custom_help {
                if let Some(v) = ch.enabled {
                    cfg.custom_help_enabled = v;
                }
                if let Some(msg) = ch.message {
                    cfg.custom_help_message = msg;
                }
            }
            if let Some(v) = c.disable_skin_command {
                cfg.disable_skin_command = v;
            }
            if let Some(v) = c.disable_skull_command {
                cfg.disable_skull_command = v;
            }
            if let Some(v) = c.disable_gui_command {
                cfg.disable_gui_command = v;
            }
        }

        if let Some(s) = raw.storage {
            if let Some(ds) = s.default_skins {
                apply_default_skins(&mut cfg.default_skins, ds);
            }
            if let Some(v) = s.disallow_auto_update_skin {
                cfg.disallow_auto_update_skin = v;
            }
            if let Some(v) = s.skin_expires_after {
                cfg.skin_expires_after_mins = v;
            }
            if let Some(v) = s.uuid_expires_after {
                cfg.uuid_expires_after_mins = v;
            }
        }

        if let Some(srv) = raw.server {
            if let Some(v) = srv.resource_pack_fix {
                cfg.resource_pack_fix = v;
            }
            if let Some(snd) = srv.sound {
                if let Some(v) = snd.enabled {
                    cfg.sound_enabled = v;
                }
                if let Some(v) = snd.value {
                    cfg.sound_value = v;
                }
            }
        }

        if let Some(login) = raw.login
            && let Some(v) = login.always_apply_premium
        {
            cfg.always_apply_premium = v;
        }

        if let Some(api) = raw.api {
            if let Some(v) = api.allow_mineskin_api {
                cfg.allow_mineskin_api = v;
            }
            if let Some(key) = api.mineskin_api_key {
                let trimmed = key.trim();
                if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("key") {
                    cfg.mineskin_api_key = Some(trimmed.to_owned());
                } else {
                    cfg.mineskin_api_key = None;
                }
            }
            if let Some(v) = api.mineskin_secret_skins {
                cfg.mineskin_secret_skins = v;
            }
            if let Some(v) = api.mineskin_timeout_secs {
                cfg.api_timeout_secs = v.max(1);
            }
            if let Some(v) = api.fetch_recommended_skins {
                cfg.fetch_recommended_skins = v;
            }
            if let Some(v) = api.mojang_batch_window_seconds {
                cfg.mojang_batch_window_secs = v;
            }
            if let Some(v) = api.ely_by_enabled {
                cfg.ely_by_enabled = v;
            }
        }

        if let Some(adv) = raw.advanced {
            if let Some(v) = adv.disable_on_join_skins {
                cfg.disable_on_join_skins = v;
            }
            if let Some(v) = adv.no_connections {
                cfg.no_connections = v;
            }
        }

        if let Some(dev) = raw.dev
            && let Some(v) = dev.debug
        {
            cfg.debug = v;
        }

        // Legacy/top-level fallbacks (SkinsRestorer v14 / custom configs)
        if let Some(v) = raw.skin_without_perm {
            cfg.skin_without_perm = v;
        }
        if let Some(v) = raw.per_skin_permissions {
            cfg.per_skin_permissions = v;
        }
        if let Some(v) = raw.allow_mineskin_api {
            cfg.allow_mineskin_api = v;
        }
        if let Some(v) = raw.disallow_auto_update_skin {
            cfg.disallow_auto_update_skin = v;
        }
        if let Some(v) = raw.skin_expires_after {
            cfg.skin_expires_after_mins = v;
        }
        if let Some(ds) = raw.default_skins {
            apply_default_skins(&mut cfg.default_skins, ds);
        }

        Ok(cfg)
    }

    /// Returns true if `skin_name` is blocked by `commands.disabledSkins`.
    pub fn is_skin_disabled(&self, skin_name: &str) -> bool {
        if !self.disabled_skins.enabled {
            return false;
        }
        let needle = skin_name.trim().to_ascii_lowercase();
        self.disabled_skins.list.iter().any(|entry| entry == &needle)
    }

    /// Returns true if `url` is allowed by `commands.restrictSkinUrls`.
    /// Validates proper `https://`/`http://` host boundaries to prevent prefix-bypass SSRF
    /// (e.g. `https://i.imgur.com.evil.com/x.png` or `https://i.imgur.com@127.0.0.1/x.png`).
    pub fn is_url_allowed(&self, url: &str) -> bool {
        if !self.restrict_skin_urls.enabled {
            return true;
        }
        let trimmed = url.trim();
        let Some((scheme, rest)) = trimmed.split_once("://") else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
            return false;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.contains('@') || authority.is_empty() {
            return false;
        }
        let host = authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if host.is_empty() {
            return false;
        }
        let lower_full = trimmed.to_ascii_lowercase();
        self.restrict_skin_urls.list.iter().any(|prefix| {
            let p = prefix.trim().to_ascii_lowercase();
            let Some((_, p_rest)) = p.split_once("://") else {
                return false;
            };
            let p_host = p_rest
                .split(['/', '?', '#', ':'])
                .next()
                .unwrap_or("");
            if p_host.is_empty() || host != p_host {
                return false;
            }
            lower_full.starts_with(&p)
        })
    }

    /// Returns true if per-skin permissions are actively enforced.
    pub fn per_skin_perms_active(&self) -> bool {
        if !self.per_skin_permissions {
            return false;
        }
        let consent = self.per_skin_permissions_consent.trim();
        consent.is_empty() || consent.eq_ignore_ascii_case("I will follow the rules")
    }

    /// Skin cache TTL in seconds (`0` means always expired / re-fetch).
    pub const fn skin_ttl_secs(&self) -> i64 {
        let mins = if self.skin_expires_after_mins > (i64::MAX as u64) / 60 {
            (i64::MAX as u64) / 60
        } else {
            self.skin_expires_after_mins
        };
        (mins as i64).saturating_mul(60)
    }

    /// UUID cache TTL in seconds (`0` means always expired / re-fetch).
    pub const fn uuid_ttl_secs(&self) -> i64 {
        (self.uuid_expires_after_mins as i64).saturating_mul(60)
    }

    /// Picks a default skin entry when `defaultSkins.enabled` is true.
    ///
    /// If `is_premium` is true and `apply_for_premium` is false, returns `None`.
    /// When `random` is true and multiple entries exist, picks uniformly at random;
    /// otherwise picks the first entry. May return `"<random>"` for the caller to
    /// resolve from recommended skins.
    pub fn pick_default_skin(&self, is_premium: bool) -> Option<String> {
        if !self.default_skins.enabled || self.default_skins.list.is_empty() {
            return None;
        }
        if is_premium && !self.default_skins.apply_for_premium {
            return None;
        }
        if self.default_skins.random && self.default_skins.list.len() > 1 {
            let idx = rand::rng().random_range(0..self.default_skins.list.len());
            self.default_skins.list.get(idx).cloned()
        } else {
            self.default_skins.list.first().cloned()
        }
    }

    /// Parses `server.sound.value` (e.g. `"ENTITY_PLAYER_TELEPORT, 0.7"`) into
    /// `(minecraft_sound_id, volume)`.
    pub fn parsed_sound(&self) -> Option<(String, f32)> {
        if !self.sound_enabled {
            return None;
        }
        let mut parts = self.sound_value.split(',');
        let raw_name = parts.next()?.trim();
        if raw_name.is_empty() {
            return None;
        }
        let volume = parts
            .next()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.7);
        let id = if raw_name.contains(':') {
            raw_name.to_ascii_lowercase()
        } else {
            let lower = raw_name.to_ascii_lowercase();
            // Convert Bukkit enum style ENTITY_PLAYER_TELEPORT -> minecraft:entity.player.teleport
            format!("minecraft:{}", lower.replace('_', "."))
        };
        Some((id, volume))
    }

    /// Prefix prepended to player chat messages unless `messages.disablePrefix` is true.
    pub fn prefix(&self) -> &'static str {
        if self.disable_prefix {
            ""
        } else {
            "<dark_gray>[<gold>SkinBridge<dark_gray>] <reset>"
        }
    }
}

/// Resolves the sibling `../SkinsRestorer` directory relative to `plugins/skinbridge`.
pub fn sibling_skinsrestorer_dir(data_dir: &Path) -> PathBuf {
    data_dir
        .parent()
        .unwrap_or_else(|| Path::new("plugins"))
        .join("SkinsRestorer")
}

fn apply_default_skins(dst: &mut DefaultSkinsConfig, src: RawDefaultSkins) {
    if let Some(v) = src.enabled {
        dst.enabled = v;
    }
    if let Some(v) = src.apply_for_premium {
        dst.apply_for_premium = v;
    }
    if let Some(v) = src.random {
        dst.random = v;
    }
    if let Some(list) = src.list {
        dst.list = list
            .into_iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect();
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawSrConfig {
    messages: Option<RawMessages>,
    commands: Option<RawCommands>,
    storage: Option<RawStorage>,
    server: Option<RawServer>,
    login: Option<RawLogin>,
    api: Option<RawApi>,
    advanced: Option<RawAdvanced>,
    dev: Option<RawDev>,
    // Legacy top-level aliases
    skin_without_perm: Option<bool>,
    per_skin_permissions: Option<bool>,
    #[serde(rename = "allowMineSkinAPI")]
    allow_mineskin_api: Option<bool>,
    disallow_auto_update_skin: Option<bool>,
    skin_expires_after: Option<u64>,
    default_skins: Option<RawDefaultSkins>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawMessages {
    locale: Option<String>,
    disable_prefix: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawCommands {
    force_default_permissions: Option<bool>,
    skin_without_perm: Option<bool>,
    skin_change_cooldown: Option<u64>,
    skin_error_cooldown: Option<u64>,
    skull_get_cooldown: Option<u64>,
    skull_error_cooldown: Option<u64>,
    restrict_skin_urls: Option<RawStringToggleList>,
    disabled_skins: Option<RawStringToggleList>,
    per_skin_permissions: Option<bool>,
    per_skin_permissions_consent: Option<String>,
    max_history_length: Option<usize>,
    max_favourite_length: Option<usize>,
    custom_help: Option<RawCustomHelp>,
    disable_skin_command: Option<bool>,
    disable_skull_command: Option<bool>,
    #[serde(rename = "disableGUICommand")]
    disable_gui_command: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawStringToggleList {
    enabled: Option<bool>,
    list: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawCustomHelp {
    enabled: Option<bool>,
    message: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawStorage {
    default_skins: Option<RawDefaultSkins>,
    disallow_auto_update_skin: Option<bool>,
    skin_expires_after: Option<u64>,
    uuid_expires_after: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawDefaultSkins {
    enabled: Option<bool>,
    apply_for_premium: Option<bool>,
    random: Option<bool>,
    list: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawServer {
    resource_pack_fix: Option<bool>,
    sound: Option<RawSound>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawSound {
    enabled: Option<bool>,
    value: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawLogin {
    always_apply_premium: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawApi {
    #[serde(rename = "allowMineSkinAPI")]
    allow_mineskin_api: Option<bool>,
    #[serde(rename = "mineskinAPIKey")]
    mineskin_api_key: Option<String>,
    mineskin_secret_skins: Option<bool>,
    mineskin_timeout_secs: Option<u64>,
    fetch_recommended_skins: Option<bool>,
    mojang_batch_window_seconds: Option<u64>,
    ely_by_enabled: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawAdvanced {
    disable_on_join_skins: Option<bool>,
    no_connections: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawDev {
    debug: Option<bool>,
}
