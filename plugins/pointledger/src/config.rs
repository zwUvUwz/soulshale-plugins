//! Configuration loading for `PlayerPoints/config.yml` and `commands/points.yml`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Default `plugins/pointledger/config.toml` template.
pub const DEFAULT_PLUGIN_CONFIG_TOML: &str = r#"# PointLedger host wrapper configuration.
# When sibling `../PlayerPoints/` exists, config.yml, commands/points.yml,
# locale/*.yml, and playerpoints.db are read directly from it unless overridden.
# playerpoints_dir = ""
# db_path = ""
"#;

/// Optional plugin-level TOML overrides (`plugins/pointledger/config.toml`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PluginConfig {
    pub playerpoints_dir: String,
    pub db_path: String,
}

impl PluginConfig {
    pub fn load_from_path(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    /// Resolves the active `PlayerPoints` directory (sibling `../PlayerPoints` if present).
    pub fn resolve_playerpoints_dir(&self, data_dir: &Path) -> PathBuf {
        let trimmed = self.playerpoints_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        if let Some(parent) = data_dir.parent() {
            let sibling = parent.join("PlayerPoints");
            if sibling.is_dir() {
                return sibling;
            }
        }
        data_dir.to_path_buf()
    }

    /// Resolves the active SQLite database file path.
    pub fn resolve_db_path(&self, playerpoints_dir: &Path) -> PathBuf {
        let trimmed = self.db_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        playerpoints_dir.join("playerpoints.db")
    }
}

/// 1:1 `PlayerPoints/config.yml` representation.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct PointsConfig {
    pub locale: String,
    /// Parsed for config parity only; `pointledger` NEVER registers on `contract::ECONOMY`.
    pub vault: bool,
    pub vault_priority: String,
    pub treasury: bool,
    pub treasury_priority: String,
    pub leaderboard_per_page: usize,
    pub cache_duration: u64,
    pub bungeecord_send_updates: bool,
    pub leaderboard_disable: bool,
    pub leaderboard_placeholder_entries: usize,
    pub leaderboard_placeholder_refresh_interval: u64,
    pub starting_balance: i64,
    pub minimum_pay_amount: i64,
    pub tab_complete_show_all_players: bool,
    pub cached_account_list_refresh_interval: u64,
    pub show_non_player_accounts_on_leaderboards: bool,
    pub log_transactions: bool,
    pub vote: VoteConfig,
    pub base_command_redirect: String,
    pub legacy_database_mode: LegacyDatabaseConfig,
    pub mysql_settings: MysqlConfig,
}

impl Default for PointsConfig {
    fn default() -> Self {
        Self {
            locale: "en_US".to_owned(),
            vault: false,
            vault_priority: "Low".to_owned(),
            treasury: false,
            treasury_priority: "LOW".to_owned(),
            leaderboard_per_page: 10,
            cache_duration: 30,
            bungeecord_send_updates: true,
            leaderboard_disable: false,
            leaderboard_placeholder_entries: 10,
            leaderboard_placeholder_refresh_interval: 15,
            starting_balance: 0,
            minimum_pay_amount: -1,
            tab_complete_show_all_players: false,
            cached_account_list_refresh_interval: 300,
            show_non_player_accounts_on_leaderboards: false,
            log_transactions: true,
            vote: VoteConfig::default(),
            base_command_redirect: "me".to_owned(),
            legacy_database_mode: LegacyDatabaseConfig::default(),
            mysql_settings: MysqlConfig::default(),
        }
    }
}

impl PointsConfig {
    /// Loads `config.yml` from `primary_dir`, falling back to `fallback_dir`, then defaults.
    pub fn load_with_fallback(
        primary_dir: &Path,
        fallback_dir: &Path,
    ) -> (Self, Option<PathBuf>, Option<String>) {
        let candidates = [primary_dir.join("config.yml"), fallback_dir.join("config.yml")];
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

    /// Parses YAML text into a sanitized `PointsConfig`.
    pub fn from_yaml(raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut cfg: Self = serde_yaml::from_str(raw)?;
        cfg.sanitize();
        Ok(cfg)
    }

    fn sanitize(&mut self) {
        if self.leaderboard_per_page == 0 {
            self.leaderboard_per_page = 10;
        }
        if self.starting_balance < 0 {
            self.starting_balance = 0;
        }
        if self.locale.trim().is_empty() {
            self.locale = "en_US".to_owned();
        }
    }
}

/// Votifier section in `config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct VoteConfig {
    pub enabled: bool,
    pub amount: i64,
    pub online: bool,
}

impl Default for VoteConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            amount: 100,
            online: false,
        }
    }
}

/// Legacy database mode section in `config.yml`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct LegacyDatabaseConfig {
    pub enabled: bool,
    pub table_name: String,
}

impl Default for LegacyDatabaseConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            table_name: "playerpoints".to_owned(),
        }
    }
}

/// MySQL section in `config.yml` (parsed for parity; runtime uses SQLite WAL).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MysqlConfig {
    pub enabled: bool,
    pub hostname: String,
    pub port: u16,
    pub database_name: String,
    pub user_name: String,
    pub user_password: String,
    pub use_ssl: bool,
    pub connection_pool_size: u32,
}

impl Default for MysqlConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hostname: "127.0.0.1".to_owned(),
            port: 3306,
            database_name: String::new(),
            user_name: String::new(),
            user_password: String::new(),
            use_ssl: false,
            connection_pool_size: 3,
        }
    }
}

/// One customizable subcommand entry in `commands/points.yml`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct SubcommandConfig {
    pub name: String,
    pub aliases: Vec<String>,
    pub subcommands: BTreeMap<String, SubcommandConfig>,
}

/// 1:1 `PlayerPoints/commands/points.yml` representation.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct CommandsConfig {
    pub enabled: bool,
    pub name: String,
    pub aliases: Vec<String>,
    pub priority: bool,
    pub subcommands: BTreeMap<String, SubcommandConfig>,
}

impl Default for CommandsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            name: "points".to_owned(),
            aliases: vec!["p".to_owned()],
            priority: false,
            subcommands: BTreeMap::new(),
        }
    }
}

impl CommandsConfig {
    /// Loads `commands/points.yml` from `primary_dir`, falling back to `fallback_dir`, then defaults.
    pub fn load_with_fallback(primary_dir: &Path, fallback_dir: &Path) -> Self {
        let candidates = [
            primary_dir.join("commands").join("points.yml"),
            fallback_dir.join("commands").join("points.yml"),
        ];
        for path in candidates {
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(mut cfg) = serde_yaml::from_str::<Self>(&raw)
            {
                if cfg.name.trim().is_empty() {
                    cfg.name = "points".to_owned();
                }
                return cfg;
            }
        }
        Self::default()
    }

    /// Parses YAML text into `CommandsConfig`.
    pub fn from_yaml(raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut cfg: Self = serde_yaml::from_str(raw)?;
        if cfg.name.trim().is_empty() {
            cfg.name = "points".to_owned();
        }
        Ok(cfg)
    }

    /// Returns the configured name for a subcommand key, defaulting to `default_name`.
    pub fn subcommand_name(&self, key: &str, default_name: &str) -> String {
        self.subcommands
            .get(key)
            .map(|s| s.name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(default_name)
            .to_owned()
    }

    /// Returns the configured aliases for a subcommand key.
    pub fn subcommand_aliases(&self, key: &str) -> Vec<String> {
        self.subcommands
            .get(key)
            .map(|s| {
                s.aliases
                    .iter()
                    .map(|a| a.trim())
                    .filter(|a| !a.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns nested subcommand name (e.g. `account` -> `create`).
    pub fn nested_subcommand_name(&self, parent: &str, child: &str, default_name: &str) -> String {
        self.subcommands
            .get(parent)
            .and_then(|p| p.subcommands.get(child))
            .map(|s| s.name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(default_name)
            .to_owned()
    }

    /// Returns all unique root command labels (`name` followed by `aliases`).
    pub fn root_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        let primary = self.name.trim().to_ascii_lowercase();
        if !primary.is_empty() {
            out.push(primary);
        }
        for alias in &self.aliases {
            let a = alias.trim().to_ascii_lowercase();
            if !a.is_empty() && !out.contains(&a) {
                out.push(a);
            }
        }
        out
    }
}
