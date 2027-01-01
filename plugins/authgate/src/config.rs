//! Configuration loading with `SparkLogin/config.yml` parity and `config.toml` overrides.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::crypto::HashAlgorithm;

/// Default `plugins/authgate/config.toml` wrapper configuration.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# AuthGate host wrapper configuration.
# When sibling `../SparkLogin/` exists, config.yml, lang/*.yml, and database.db
# are read directly from it unless overridden below.
# sparklogin_dir = ""
# db_path = ""
# hash_algorithm = "argon2id" # "argon2id" or "bcrypt"
# login_timeout_seconds = 60
# reminder_interval_seconds = 5
# language = "en_US"
"#;

/// Default allowed commands while unauthenticated.
pub fn default_allowed_commands() -> Vec<String> {
    vec![
        "login".to_owned(),
        "l".to_owned(),
        "register".to_owned(),
        "reg".to_owned(),
    ]
}

/// Optional plugin-level TOML overrides (`plugins/authgate/config.toml`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PluginConfig {
    /// Explicit path to a SparkLogin plugin directory.
    pub sparklogin_dir: String,
    /// Explicit path to the SQLite database file.
    pub db_path: String,
    /// Optional hash algorithm override (`"argon2id"` or `"bcrypt"`).
    pub hash_algorithm: Option<String>,
    /// Optional login timeout override in seconds (`0` disables timeout kick).
    pub login_timeout_seconds: Option<u64>,
    /// Optional reminder interval override in seconds.
    pub reminder_interval_seconds: Option<u64>,
    /// Optional language file override (e.g. `"en_US"`).
    pub language: Option<String>,
    /// Optional allowed pre-auth command labels override.
    pub allowed_commands: Option<Vec<String>>,
}

impl PluginConfig {
    /// Loads `config.toml` from `path`, falling back to defaults on missing or invalid file.
    pub fn load_from_path(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    /// Resolves the active SparkLogin directory (sibling `../SparkLogin` if present, else `data_dir`).
    pub fn resolve_sparklogin_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.sparklogin_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("SparkLogin");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the active SQLite database file path.
    pub fn resolve_db_path(
        &self,
        sparklogin_dir: &Path,
        data_dir: &Path,
        configured_file: &str,
    ) -> PathBuf {
        let trimmed = self.db_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        let file_name = if configured_file.trim().is_empty() {
            "database.db"
        } else {
            configured_file.trim()
        };
        let primary = sparklogin_dir.join(file_name);
        if sparklogin_dir.is_dir() || primary.is_file() {
            return primary;
        }
        data_dir.join(file_name)
    }
}

/// Configuration representation matching `SparkLogin/config.yml` with AuthGate extensions.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SparkLoginConfig {
    /// Database settings.
    pub database: DatabaseConfig,
    /// In-memory account cache settings.
    pub cache: CacheConfig,
    /// Security and brute-force protection settings.
    pub security: SecurityConfig,
    /// Registration password policy and IP limits.
    pub registration: RegistrationConfig,
    /// Automatic session restoration settings.
    pub session: SessionConfig,
    /// Active localization code (e.g. `en_US`).
    pub language: String,
}

impl Default for SparkLoginConfig {
    fn default() -> Self {
        Self {
            database: DatabaseConfig::default(),
            cache: CacheConfig::default(),
            security: SecurityConfig::default(),
            registration: RegistrationConfig::default(),
            session: SessionConfig::default(),
            language: "en_US".to_owned(),
        }
    }
}

impl SparkLoginConfig {
    /// Loads `config.yml` from `primary_dir`, falling back to `fallback_dir`, then defaults.
    pub fn load_with_fallback(
        primary_dir: &Path,
        fallback_dir: &Path,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [
            primary_dir.join("config.yml"),
            fallback_dir.join("config.yml"),
        ];
        for path in candidates {
            if path.is_file() {
                match fs::read_to_string(&path) {
                    Ok(raw) => match serde_yaml::from_str::<Self>(&raw) {
                        Ok(mut cfg) => {
                            cfg.sanitize();
                            return (cfg, Some(path), None);
                        }
                        Err(e) => {
                            return (
                                Self::default(),
                                Some(path.clone()),
                                Some(format!("failed to parse {}: {e}", path.display())),
                            );
                        }
                    },
                    Err(e) => {
                        return (
                            Self::default(),
                            Some(path.clone()),
                            Some(format!("failed to read {}: {e}", path.display())),
                        );
                    }
                }
            }
        }
        (Self::default(), None, None)
    }

    /// Parses YAML text into a sanitized `SparkLoginConfig`.
    pub fn from_yaml_str(raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut cfg: Self = serde_yaml::from_str(raw)?;
        cfg.sanitize();
        Ok(cfg)
    }

    /// Applies optional overrides from `PluginConfig` (`config.toml`).
    pub fn apply_overrides(&mut self, plugin_cfg: &PluginConfig) {
        if let Some(ref algo) = plugin_cfg.hash_algorithm {
            let trimmed = algo.trim();
            if !trimmed.is_empty() {
                self.security.hash_algorithm = trimmed.to_owned();
            }
        }
        if let Some(timeout) = plugin_cfg.login_timeout_seconds {
            self.security.login_timeout_seconds = timeout;
        }
        if let Some(interval) = plugin_cfg.reminder_interval_seconds {
            self.security.reminder_interval_seconds = interval;
        }
        if let Some(ref lang) = plugin_cfg.language {
            let trimmed = lang.trim();
            if !trimmed.is_empty() {
                self.language = trimmed.to_owned();
            }
        }
        if let Some(ref cmds) = plugin_cfg.allowed_commands
            && !cmds.is_empty()
        {
            self.security.allowed_commands = cmds.clone();
        }
        self.sanitize();
    }

    /// Enforces safe bounds on all configuration parameters.
    pub fn sanitize(&mut self) {
        if self.database.file.trim().is_empty() {
            self.database.file = "database.db".to_owned();
        }
        self.security.bcrypt_cost_factor = self.security.bcrypt_cost_factor.clamp(4, 31);
        if self.security.max_login_attempts == 0 {
            self.security.max_login_attempts = 1;
        }
        if self.security.reminder_interval_seconds == 0 {
            self.security.reminder_interval_seconds = 5;
        }
        if self.security.allowed_commands.is_empty() {
            self.security.allowed_commands = default_allowed_commands();
        } else {
            self.security.allowed_commands = self
                .security
                .allowed_commands
                .iter()
                .map(|c| c.trim().trim_start_matches('/').to_ascii_lowercase())
                .filter(|c| !c.is_empty())
                .collect();
            if self.security.allowed_commands.is_empty() {
                self.security.allowed_commands = default_allowed_commands();
            }
        }
        if self.registration.min_password_length == 0 {
            self.registration.min_password_length = 1;
        }
        if self.registration.max_password_length < self.registration.min_password_length {
            self.registration.max_password_length = self.registration.min_password_length.max(64);
        }
        if self.language.trim().is_empty() {
            self.language = "en_US".to_owned();
        }
    }

    /// Returns the active password hashing algorithm for new registrations and password changes.
    pub fn hash_algorithm(&self) -> HashAlgorithm {
        HashAlgorithm::parse(&self.security.hash_algorithm)
    }
}

/// `database:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct DatabaseConfig {
    /// Database backend type (`SQLITE`).
    #[serde(rename = "type")]
    pub db_type: String,
    /// SQLite database filename relative to the plugin directory.
    pub file: String,
    /// HikariCP pool settings (preserved for config parity).
    pub pool: PoolConfig,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            db_type: "SQLITE".to_owned(),
            file: "database.db".to_owned(),
            pool: PoolConfig::default(),
        }
    }
}

/// `database.pool:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PoolConfig {
    /// Maximum connection lifetime in milliseconds.
    pub max_lifetime_ms: u64,
    /// Idle timeout in milliseconds.
    pub idle_timeout_ms: u64,
    /// Connection timeout in milliseconds.
    pub connection_timeout_ms: u64,
    /// Maximum pool size.
    pub maximum_pool_size: u32,
    /// Minimum idle connections.
    pub minimum_idle: u32,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_lifetime_ms: 1_800_000,
            idle_timeout_ms: 600_000,
            connection_timeout_ms: 10_000,
            maximum_pool_size: 10,
            minimum_idle: 5,
        }
    }
}

/// `cache:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct CacheConfig {
    /// Account cache TTL in minutes (`0` disables caching).
    pub account_ttl_minutes: u64,
    /// Maximum cached accounts (`0` = unlimited).
    pub max_size: usize,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            account_ttl_minutes: 5,
            max_size: 1000,
        }
    }
}

/// `security:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SecurityConfig {
    /// BCrypt cost factor (used when `hash-algorithm: bcrypt`).
    pub bcrypt_cost_factor: u32,
    /// Password hash algorithm for new hashes (`argon2id` default, or `bcrypt`).
    pub hash_algorithm: String,
    /// Maximum failed login attempts before disconnect.
    pub max_login_attempts: u32,
    /// Delay between consecutive failed login attempts in milliseconds.
    pub brute_force_delay_ms: u64,
    /// Whether IP changes invalidate existing auto-login sessions.
    pub require_login_on_ip_change: bool,
    /// Seconds an unauthenticated player has before being kicked (`0` = disabled).
    pub login_timeout_seconds: u64,
    /// Interval in seconds between auth reminder prompts.
    pub reminder_interval_seconds: u64,
    /// Command labels permitted before authentication.
    pub allowed_commands: Vec<String>,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            bcrypt_cost_factor: 12,
            hash_algorithm: "argon2id".to_owned(),
            max_login_attempts: 3,
            brute_force_delay_ms: 1500,
            require_login_on_ip_change: true,
            login_timeout_seconds: 60,
            reminder_interval_seconds: 5,
            allowed_commands: default_allowed_commands(),
        }
    }
}

/// `registration:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct RegistrationConfig {
    /// Minimum password character length.
    pub min_password_length: usize,
    /// Maximum password character length.
    pub max_password_length: usize,
    /// Require a matching confirmation password argument on `/register`.
    pub require_confirmation_field: bool,
    /// Maximum accounts per IP address (`0` = unlimited).
    pub max_accounts_per_ip: usize,
    /// Kick players exceeding `max-accounts-per-ip` (when `false`, warn and allow).
    pub kick_on_limit: bool,
}

impl Default for RegistrationConfig {
    fn default() -> Self {
        Self {
            min_password_length: 6,
            max_password_length: 64,
            require_confirmation_field: true,
            max_accounts_per_ip: 3,
            kick_on_limit: true,
        }
    }
}

/// `session:` block in `SparkLogin/config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct SessionConfig {
    /// Enable automatic session restoration on reconnect.
    pub enabled: bool,
    /// Session validity duration in hours.
    pub duration_hours: u64,
    /// Keep sessions valid across server restarts.
    pub persistent: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            duration_hours: 12,
            persistent: true,
        }
    }
}
