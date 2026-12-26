//! Configuration (`config.toml` + optional `contexts.json`) matching LuckPerms semantics.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Default `config.toml` written on first startup.
pub const DEFAULT_CONFIG_TOML: &str = r#"# PermCore configuration (1:1 LuckPerms-compatible permissions engine)
server = "global"
claim-permission-slot = true
primary-group-calculation = "parents-by-weight"
inheritance-traversal = "depth-first-pre-order"
temporary-add-behaviour = "deny"
prevent-primary-group-removal = false
use-server-uuid-cache = false
log-notify = true
auto-create-default-group = true

[meta-formatting]
prefix-format = "highest"
suffix-format = "highest"

[web-editor]
enabled = true
bind = "127.0.0.1:8780"
public-url = "http://127.0.0.1:8780"
token-ttl-seconds = 1800
keystore-path = "editor-keystore.json"
"#;

/// How a player's primary group is calculated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrimaryGroupCalc {
    /// Highest-weight inherited group (LuckPerms default).
    #[default]
    ParentsByWeight,
    /// Stored primary group column on `luckperms_players`.
    Stored,
    /// Always prefer highest-weight parent, falling back to stored, then `default`.
    ParentsByWeightNotAllOfThem,
}

/// Group inheritance traversal algorithm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InheritanceTraversal {
    /// Depth-first pre-order (LuckPerms default).
    #[default]
    DepthFirstPreOrder,
    /// Breadth-first traversal.
    BreadthFirst,
}

/// Behaviour when adding a temporary node that already exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TempAddBehaviour {
    /// Deny duplicate temporary adds (LuckPerms default).
    #[default]
    Deny,
    /// Add the new duration onto the existing expiry.
    Accumulate,
    /// Replace the existing expiry with the new one.
    Replace,
}

/// Meta formatting configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct MetaFormattingConfig {
    /// Prefix selection rule (`highest`, `highest-own`, `highest-inherited`).
    pub prefix_format: String,
    /// Suffix selection rule (`highest`, `highest-own`, `highest-inherited`).
    pub suffix_format: String,
}

impl Default for MetaFormattingConfig {
    fn default() -> Self {
        Self {
            prefix_format: "highest".to_owned(),
            suffix_format: "highest".to_owned(),
        }
    }
}

/// Self-hosted Web Editor HTTP/WS server configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct WebEditorConfig {
    /// Whether the embedded HTTP/WS editor server starts on plugin enable.
    pub enabled: bool,
    /// Local socket bind address. Use `"127.0.0.1:0"` (default) to let the OS assign a free port automatically.
    pub bind: String,
    /// Optional public URL or domain (e.g. `"https://perm.example.com"`). Leave empty (`""`) or `"auto"`
    /// to build `http://<server-ip-or-127.0.0.1>:<actual_bound_port>` automatically.
    pub public_url: String,
    /// Editor session token & staged diff TTL in seconds.
    pub token_ttl_seconds: u64,
    /// Path (relative to plugin data dir) to `editor-keystore.json`.
    pub keystore_path: String,
}

impl Default for WebEditorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: "127.0.0.1:0".to_owned(),
            public_url: "auto".to_owned(),
            token_ttl_seconds: 1800,
            keystore_path: "editor-keystore.json".to_owned(),
        }
    }
}

impl WebEditorConfig {
    /// Resolves the advertised base URL for `/pc editor` and `/pc info`.
    ///
    /// Priority:
    /// 1. Explicit `public-url` domain/URL (when non-empty and not `"auto"`).
    /// 2. `server-ip` from `server.properties` (if set and non-loopback) + `actual_port`.
    /// 3. Fallback `http://127.0.0.1:<actual_port>`.
    #[must_use]
    pub fn resolve_public_url(&self, bound_addr: std::net::SocketAddr) -> String {
        let configured = self.public_url.trim().trim_end_matches('/');
        if !configured.is_empty() && !configured.eq_ignore_ascii_case("auto") {
            return configured.to_owned();
        }
        let port = bound_addr.port();
        if let Some(ip) = read_server_ip_from_properties() {
            return format!("http://{ip}:{port}");
        }
        let host = if bound_addr.ip().is_unspecified() {
            "127.0.0.1".to_owned()
        } else {
            bound_addr.ip().to_string()
        };
        format!("http://{host}:{port}")
    }
}

fn read_server_ip_from_properties() -> Option<String> {
    let raw = std::fs::read_to_string("server.properties").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("server-ip=") {
            let ip = val.trim();
            if !ip.is_empty() && ip != "0.0.0.0" && ip != "::" {
                return Some(ip.to_owned());
            }
        }
    }
    None
}

/// LuckPerms-compatible `contexts.json`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct ContextsFile {
    /// Contexts applied to every check on this server.
    pub static_contexts: BTreeMap<String, String>,
    /// Contexts applied by default to commands if unspecified.
    pub default_contexts: BTreeMap<String, String>,
}

/// Root PermCore configuration.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct PermCoreConfig {
    /// Server name context (`"global"` disables adding a `server=` context).
    pub server: String,
    /// Whether to claim `soulshale.slots::permissions` during `load()`.
    pub claim_permission_slot: bool,
    /// Primary group resolution strategy.
    pub primary_group_calculation: PrimaryGroupCalc,
    /// Group inheritance graph traversal algorithm.
    pub inheritance_traversal: InheritanceTraversal,
    /// Duplicate temporary node add behaviour.
    pub temporary_add_behaviour: TempAddBehaviour,
    /// Prevent removing a player's primary group parent node.
    pub prevent_primary_group_removal: bool,
    /// Whether to consult server user cache for UUID lookups.
    pub use_server_uuid_cache: bool,
    /// Broadcast mutation logs to operators with notify enabled.
    pub log_notify: bool,
    /// Auto-create the `default` group on fresh databases.
    pub auto_create_default_group: bool,
    /// Meta formatting rules.
    pub meta_formatting: MetaFormattingConfig,
    /// Self-hosted Web Editor settings.
    pub web_editor: WebEditorConfig,
    /// Loaded from `contexts.json` (not persisted into `config.toml`).
    #[serde(skip)]
    pub contexts: ContextsFile,
}

impl Default for PermCoreConfig {
    fn default() -> Self {
        Self {
            server: "global".to_owned(),
            claim_permission_slot: true,
            primary_group_calculation: PrimaryGroupCalc::ParentsByWeight,
            inheritance_traversal: InheritanceTraversal::DepthFirstPreOrder,
            temporary_add_behaviour: TempAddBehaviour::Deny,
            prevent_primary_group_removal: false,
            use_server_uuid_cache: false,
            log_notify: true,
            auto_create_default_group: true,
            meta_formatting: MetaFormattingConfig::default(),
            web_editor: WebEditorConfig::default(),
            contexts: ContextsFile::default(),
        }
    }
}

impl PermCoreConfig {
    /// Loads `config.toml` and `contexts.json` from `data_dir`, creating defaults if absent.
    pub fn load_from_dir(data_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(data_dir)
            .map_err(|e| format!("failed to create data dir {}: {e}", data_dir.display()))?;

        let cfg_path = data_dir.join("config.toml");
        if !cfg_path.exists() {
            fs::write(&cfg_path, DEFAULT_CONFIG_TOML)
                .map_err(|e| format!("failed to write default config.toml: {e}"))?;
        }
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("failed to read config.toml: {e}"))?;
        let mut cfg: PermCoreConfig =
            toml::from_str(&raw).map_err(|e| format!("invalid config.toml: {e}"))?;

        let ctx_path = data_dir.join("contexts.json");
        if ctx_path.exists() {
            let ctx_raw = fs::read_to_string(&ctx_path)
                .map_err(|e| format!("failed to read contexts.json: {e}"))?;
            cfg.contexts = serde_json::from_str(&ctx_raw)
                .map_err(|e| format!("invalid contexts.json: {e}"))?;
        }
        cfg.server = cfg.server.trim().to_ascii_lowercase();
        if cfg.server.is_empty() {
            cfg.server = "global".to_owned();
        }
        Ok(cfg)
    }
}
