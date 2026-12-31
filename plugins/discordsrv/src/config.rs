//! YAML configuration loader matching `DiscordSRV` (`config.yml`, `linking.yml`,
//! `messages.yml`, `alerts.yml`).
//!
//! Resolves sibling `../DiscordSRV/` first, falling back to `plugins/discordsrv/`.
//! The real `BotToken` is ALWAYS masked in `Debug`, logs, and status output.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value;

/// Placeholder values treated as "unconfigured / offline mode".
const PLACEHOLDER_TOKENS: &[&str] = &[
    "",
    "BOTTOKEN",
    "YOUR_BOT_TOKEN",
    "CHANGE_ME",
    "TOKEN_HERE",
    "NONE",
];

/// Masks a secret token so no credential characters ever appear in logs or status output.
pub fn mask_token(token: &str) -> String {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return "<unset>".to_owned();
    }
    if is_placeholder_token(trimmed) {
        return "<placeholder>".to_owned();
    }
    "<configured>".to_owned()
}

/// Returns `true` when the bot token is empty or a known placeholder value.
pub fn is_placeholder_token(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return true;
    }
    PLACEHOLDER_TOKENS
        .iter()
        .any(|p| !p.is_empty() && trimmed.eq_ignore_ascii_case(p))
}

/// Parses a hex color string (`"#00ff00"` or `"00ff00"`) or integer into `0xRRGGBB`.
pub fn parse_color(val: Option<&Value>, default: u32) -> u32 {
    match val {
        Some(Value::Number(n)) => n.as_u64().map_or(default, |v| (v & 0xFF_FFFF) as u32),
        Some(Value::String(s)) => {
            let clean = s.trim().trim_start_matches('#').trim_start_matches("0x");
            u32::from_str_radix(clean, 16)
                .map(|c| c & 0xFF_FFFF)
                .unwrap_or(default)
        }
        _ => default,
    }
}

/// Embed formatting template for Discord notification messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedTemplate {
    /// Whether this notification is enabled.
    pub enabled: bool,
    /// Optional plain message content outside the embed.
    pub content: String,
    /// Whether to render as a Discord embed.
    pub embed_enabled: bool,
    /// Embed color parsed to RGB integer (`0xRRGGBB`).
    pub color: u32,
    /// Embed author name template.
    pub author_name: String,
    /// Embed author icon URL template.
    pub author_icon_url: String,
    /// Embed title template.
    pub title: String,
    /// Embed description template.
    pub description: String,
    /// Embed footer text template.
    pub footer_text: String,
    /// Whether to attach an ISO-8601 timestamp to the embed.
    pub timestamp: bool,
}

impl Default for EmbedTemplate {
    fn default() -> Self {
        Self {
            enabled: true,
            content: String::new(),
            embed_enabled: true,
            color: 0x00FF00,
            author_name: "%username%".to_owned(),
            author_icon_url: "%embedavatarurl%".to_owned(),
            title: String::new(),
            description: String::new(),
            footer_text: String::new(),
            timestamp: false,
        }
    }
}

impl EmbedTemplate {
    fn from_yaml(value: Option<&Value>, default: Self) -> Self {
        let Some(map) = value.and_then(Value::as_mapping) else {
            return default;
        };
        let get = |k: &str| map.get(Value::String(k.to_owned()));
        let embed_map = get("Embed").and_then(Value::as_mapping);
        let eget = |k: &str| embed_map.and_then(|m| m.get(Value::String(k.to_owned())));
        let author_map = eget("Author").and_then(Value::as_mapping);
        let title_map = eget("Title").and_then(Value::as_mapping);
        let footer_map = eget("Footer").and_then(Value::as_mapping);

        Self {
            enabled: get("Enabled")
                .and_then(Value::as_bool)
                .unwrap_or(default.enabled),
            content: get("Content")
                .and_then(Value::as_str)
                .unwrap_or(&default.content)
                .to_owned(),
            embed_enabled: eget("Enabled")
                .and_then(Value::as_bool)
                .unwrap_or(default.embed_enabled),
            color: parse_color(eget("Color"), default.color),
            author_name: author_map
                .and_then(|m| m.get(Value::String("Name".to_owned())))
                .and_then(Value::as_str)
                .unwrap_or(&default.author_name)
                .to_owned(),
            author_icon_url: author_map
                .and_then(|m| m.get(Value::String("ImageUrl".to_owned())))
                .and_then(Value::as_str)
                .unwrap_or(&default.author_icon_url)
                .to_owned(),
            title: title_map
                .and_then(|m| m.get(Value::String("Text".to_owned())))
                .and_then(Value::as_str)
                .unwrap_or(&default.title)
                .to_owned(),
            description: eget("Description")
                .and_then(Value::as_str)
                .unwrap_or(&default.description)
                .to_owned(),
            footer_text: footer_map
                .and_then(|m| m.get(Value::String("Text".to_owned())))
                .and_then(Value::as_str)
                .unwrap_or(&default.footer_text)
                .to_owned(),
            timestamp: eget("Timestamp")
                .and_then(Value::as_bool)
                .unwrap_or(default.timestamp),
        }
    }
}

/// Alert rule toggled/configured in `alerts.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertRule {
    /// Event or command trigger name (e.g. `PlayerDeath` or `/stop`).
    pub trigger: String,
    /// Target DiscordSRV logical channel key.
    pub channel: String,
    /// Plain content template.
    pub content: String,
    /// Whether the embed is enabled.
    pub embed_enabled: bool,
    /// Embed color (`0xRRGGBB`).
    pub embed_color: u32,
    /// Embed author/title summary template.
    pub embed_author: String,
    /// Embed description template.
    pub embed_description: String,
    /// Whether this alert rule is active.
    pub enabled: bool,
}

/// Account linking settings parsed from `linking.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkingConfig {
    /// Whether players must link their Discord account before playing.
    pub require_linked_to_play: bool,
    /// Minecraft IGNs that bypass link enforcement.
    pub bypass_names: Vec<String>,
    /// Whether whitelisted players bypass link enforcement.
    pub whitelisted_bypass: bool,
    /// Whether players must be in the configured Discord server.
    pub must_be_in_server: bool,
    /// Kick message shown to unlinked players.
    pub not_linked_message: String,
    /// Kick message shown when kicked for unlinking.
    pub kicked_for_unlinking_message: String,
    /// Linking code TTL in seconds.
    pub code_ttl_seconds: i64,
    /// Whether Discord DMs can redeem linking codes.
    pub dm_linking_enabled: bool,
    /// Exact length of generated and accepted account linking codes (clamped `4..=16`).
    pub code_length: usize,
    /// When `true`, only ASCII digits (`0-9`) are generated and accepted as linking codes.
    pub digits_only: bool,
    /// When `true`, DMs that do not match the exact linking code format are silently ignored
    /// so other bot DM features can operate without "invalid code" spam.
    pub ignore_non_code_dms: bool,
}

impl Default for LinkingConfig {
    fn default() -> Self {
        Self {
            require_linked_to_play: false,
            bypass_names: Vec::new(),
            whitelisted_bypass: true,
            must_be_in_server: true,
            not_linked_message: "&7You must link your &9Discord &7account to play. Code: &b{CODE} &7({INVITE})".to_owned(),
            kicked_for_unlinking_message: "&cYou have been kicked for unlinking your accounts.".to_owned(),
            code_ttl_seconds: 300,
            dm_linking_enabled: true,
            code_length: 4,
            digits_only: true,
            ignore_non_code_dms: true,
        }
    }
}

/// Chat and notification templates parsed from `messages.yml`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagesConfig {
    /// Format for Discord -> Minecraft messages when user has a role.
    pub discord_to_mc_format: String,
    /// Format for Discord -> Minecraft messages when user has no role.
    pub discord_to_mc_format_no_role: String,
    /// Format for Discord reply suffix.
    pub discord_to_mc_reply_format: String,
    /// Separator for `%allroles%`.
    pub all_roles_separator: String,
    /// Format for Minecraft -> Discord chat messages.
    pub mc_to_discord_format: String,
    /// Format for Minecraft -> Discord chat messages without a primary group.
    pub mc_to_discord_format_no_group: String,
    /// Header format for `playerlist` command.
    pub list_online_format: String,
    /// Format when no players are online for `playerlist`.
    pub list_no_online_format: String,
    /// Per-player format for `playerlist`.
    pub list_player_format: String,
    /// Separator between players in `playerlist`.
    pub list_separator: String,
    /// `/discord` invite command format.
    pub discord_command_format: String,
    /// Join notification embed template.
    pub join_message: EmbedTemplate,
    /// First-join notification embed template.
    pub first_join_message: EmbedTemplate,
    /// Leave notification embed template.
    pub leave_message: EmbedTemplate,
    /// Death notification embed template.
    pub death_message: EmbedTemplate,
    /// Advancement notification embed template.
    pub advancement_message: EmbedTemplate,
    /// Message sent to Discord when the server starts (`DiscordChatChannelServerStartupMessage`).
    pub server_startup_message: String,
    /// Message sent to Discord when the server stops (`DiscordChatChannelServerShutdownMessage`).
    pub server_shutdown_message: String,
    /// DM reply when an account linking code is redeemed (`DiscordAccountLinked`).
    pub discord_account_linked: String,
    /// DM reply when a 4-digit linking code is invalid or expired (`UnknownCode`).
    pub unknown_code: String,
    /// Console channel reply when a command is blacklisted.
    pub console_command_blacklisted: String,
    /// Embed color for server startup message (defaults to green `#00ff00`).
    pub server_startup_color: u32,
    /// Embed color for server shutdown message (defaults to red `#ff0000`).
    pub server_shutdown_color: u32,
    /// Whether to wrap server startup/shutdown messages in embeds (matches Toka BEOS DiscordSRV UX).
    pub server_lifecycle_as_embed: bool,
}

impl Default for MessagesConfig {
    fn default() -> Self {
        Self {
            discord_to_mc_format: "[<aqua>Discord</aqua> | %toprolecolor%%toprolealias%<reset>] %name%%reply% » %message%".to_owned(),
            discord_to_mc_format_no_role: "[<aqua>Discord</aqua>] %name%%reply% » %message%".to_owned(),
            discord_to_mc_reply_format: " (reply %name%)".to_owned(),
            all_roles_separator: " | ".to_owned(),
            mc_to_discord_format: "**%primarygroup%** %displayname% » %message%".to_owned(),
            mc_to_discord_format_no_group: "%displayname% » %message%".to_owned(),
            list_online_format: "**Online players (%playercount%):**".to_owned(),
            list_no_online_format: "**No online players**".to_owned(),
            list_player_format: "%displayname%".to_owned(),
            list_separator: ", ".to_owned(),
            discord_command_format: "&bJoin us on Discord at {INVITE}&b.".to_owned(),
            server_startup_message: ":white_check_mark: **Máy chủ đã khởi động**".to_owned(),
            server_shutdown_message: ":octagonal_sign: **Máy chủ đã dừng**".to_owned(),
            discord_account_linked: "Tài khoản Discord của bạn đã được liên kết với %name% (%uuid%)".to_owned(),
            unknown_code: "Mã liên kết không hợp lệ hoặc đã hết hạn, vui lòng thử lại.".to_owned(),
            console_command_blacklisted: "Lệnh `%command%` nằm trong danh sách cấm từ Discord console.".to_owned(),
            server_startup_color: 0x00FF00,
            server_shutdown_color: 0xFF0000,
            server_lifecycle_as_embed: true,
            join_message: EmbedTemplate {
                color: 0x00FF00,
                author_name: "%username% đã tham gia máy chủ".to_owned(),
                ..EmbedTemplate::default()
            },
            first_join_message: EmbedTemplate {
                color: 0xFFD700,
                author_name: "%username% đã tham gia máy chủ lần đầu tiên".to_owned(),
                ..EmbedTemplate::default()
            },
            leave_message: EmbedTemplate {
                color: 0xFF0000,
                author_name: "%username% đã rời máy chủ".to_owned(),
                ..EmbedTemplate::default()
            },
            death_message: EmbedTemplate {
                color: 0x000000,
                author_name: "%deathmessage%".to_owned(),
                ..EmbedTemplate::default()
            },
            advancement_message: EmbedTemplate {
                color: 0xFFD700,
                author_name: "%username% đã đạt được thành tựu %achievement%! tại %world%".to_owned(),
                timestamp: true,
                ..EmbedTemplate::default()
            },
        }
    }
}

/// Complete merged runtime configuration for `discordsrv`.
#[derive(Clone)]
pub struct DiscordSrvConfig {
    /// Secret Discord bot token (never displayed raw in `Debug` or logs).
    pub bot_token: String,
    /// Map of logical MC channel name -> Discord channel snowflake ID.
    pub channels: BTreeMap<String, String>,
    /// Optional Discord console channel snowflake ID.
    pub console_channel_id: Option<String>,
    /// Discord invite link displayed by `/discord`.
    pub invite_link: String,
    /// Timezone string (e.g. `Asia/Saigon`).
    pub timezone: String,
    /// Default avatar URL template.
    pub avatar_url: String,
    /// Whether `!c` console commands are allowed from chat channels.
    pub chat_console_command_enabled: bool,
    /// Prefix for chat-channel console commands (e.g. `!c`).
    pub chat_console_command_prefix: String,
    /// Whether `playerlist` command is enabled in chat channels.
    pub list_command_enabled: bool,
    /// Trigger word for `playerlist` command in chat channels.
    pub list_command_message: String,
    /// Whether console channel ignores messages from bots.
    pub console_block_bots: bool,
    /// Explicit allowlist of Discord user snowflake IDs allowed in the console channel.
    /// Default-deny: empty (along with empty `chat_console_roles_allowed`) denies all commands.
    pub console_allowed_users: Vec<String>,
    /// Blacklisted commands in the console channel.
    pub console_command_blacklist: Vec<String>,
    /// Allowed Discord role names for chat-channel `!c` commands.
    pub chat_console_roles_allowed: Vec<String>,
    /// Whitelist of commands allowed via chat-channel `!c`.
    pub chat_console_whitelist: Vec<String>,
    /// Whether chat-channel whitelist acts as a blacklist.
    pub chat_console_whitelist_as_blacklist: bool,
    /// Whether to relay server start/stop messages.
    pub alert_server_lifecycle: bool,
    /// Whether to send debug logs.
    pub debug: bool,
    /// Account linking configuration (`linking.yml`).
    pub linking: LinkingConfig,
    /// Messages & embed templates (`messages.yml`).
    pub messages: MessagesConfig,
    /// Custom event/command alert rules (`alerts.yml`).
    pub alerts: Vec<AlertRule>,
    /// Directory from which configuration was resolved.
    pub source_dir: PathBuf,
}

impl fmt::Debug for DiscordSrvConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscordSrvConfig")
            .field("bot_token", &mask_token(&self.bot_token))
            .field("channels", &self.channels)
            .field("console_channel_id", &self.console_channel_id)
            .field("invite_link", &self.invite_link)
            .field("timezone", &self.timezone)
            .field("chat_console_command_enabled", &self.chat_console_command_enabled)
            .field("chat_console_command_prefix", &self.chat_console_command_prefix)
            .field("list_command_enabled", &self.list_command_enabled)
            .field("alerts_count", &self.alerts.len())
            .field("source_dir", &self.source_dir)
            .finish()
    }
}

impl Default for DiscordSrvConfig {
    fn default() -> Self {
        Self {
            bot_token: String::new(),
            channels: BTreeMap::new(),
            console_channel_id: None,
            invite_link: String::new(),
            timezone: "UTC".to_owned(),
            avatar_url: String::new(),
            chat_console_command_enabled: false,
            chat_console_command_prefix: "!c".to_owned(),
            list_command_enabled: true,
            list_command_message: "playerlist".to_owned(),
            console_block_bots: true,
            console_allowed_users: Vec::new(),
            console_command_blacklist: vec!["stop".to_owned(), "op".to_owned(), "deop".to_owned()],
            chat_console_roles_allowed: Vec::new(),
            chat_console_whitelist: Vec::new(),
            chat_console_whitelist_as_blacklist: false,
            alert_server_lifecycle: true,
            debug: false,
            linking: LinkingConfig::default(),
            messages: MessagesConfig::default(),
            alerts: Vec::new(),
            source_dir: PathBuf::from("plugins/discordsrv"),
        }
    }
}

impl DiscordSrvConfig {
    /// Returns `true` when a non-empty, non-placeholder bot token is configured.
    pub fn has_live_token(&self) -> bool {
        !is_placeholder_token(&self.bot_token)
    }

    /// Returns a safely masked representation of the bot token.
    pub fn masked_token(&self) -> String {
        mask_token(&self.bot_token)
    }

    /// Resolves the Discord channel snowflake ID for a logical event/channel key.
    ///
    /// Follows DiscordSRV parity: tries the exact key first, then falls back to `global`,
    /// then the first configured channel entry.
    pub fn resolve_channel_id(&self, logical_key: &str) -> Option<&str> {
        if let Some(id) = self.channels.get(logical_key)
            && !id.trim().is_empty()
        {
            return Some(id.as_str());
        }
        if let Some(id) = self.channels.get("global")
            && !id.trim().is_empty()
        {
            return Some(id.as_str());
        }
        self.channels
            .values()
            .find(|id| !id.trim().is_empty())
            .map(String::as_str)
    }

    /// Returns `true` if `channel_id` matches any configured chat channel.
    pub fn is_chat_channel(&self, channel_id: &str) -> Option<String> {
        self.channels
            .iter()
            .find(|(_, v)| v.as_str() == channel_id)
            .map(|(k, _)| k.clone())
    }

    /// Returns `true` if `channel_id` is the configured console channel.
    pub fn is_console_channel(&self, channel_id: &str) -> bool {
        self.console_channel_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty() && id == channel_id)
    }

    /// Resolves the config directory (`../DiscordSRV` if it exists with `config.yml`,
    /// otherwise `data_dir`).
    pub fn resolve_config_dir(data_dir: &Path) -> PathBuf {
        if let Some(parent) = data_dir.parent() {
            let legacy = parent.join("DiscordSRV");
            if legacy.join("config.yml").is_file() {
                return legacy;
            }
        }
        data_dir.to_path_buf()
    }

    /// Loads `config.yml`, `linking.yml`, `messages.yml`, and `alerts.yml` from disk.
    pub fn load_from_data_dir(data_dir: &Path) -> (Self, Vec<String>) {
        let dir = Self::resolve_config_dir(data_dir);
        Self::load_from_dir(&dir, data_dir)
    }

    /// Loads all four YAML config files from `primary_dir` (falling back per-file to `fallback_dir`).
    pub fn load_from_dir(primary_dir: &Path, fallback_dir: &Path) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut cfg = Self {
            source_dir: primary_dir.to_path_buf(),
            ..Self::default()
        };

        let read_yaml = |file: &str, warnings: &mut Vec<String>| -> Option<Value> {
            let p1 = primary_dir.join(file);
            let path = if p1.is_file() {
                p1
            } else {
                let p2 = fallback_dir.join(file);
                if p2.is_file() { p2 } else { return None }
            };
            match fs::read_to_string(&path) {
                Ok(raw) => match serde_yaml::from_str::<Value>(&raw) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        warnings.push(format!("failed to parse {}: {e}", path.display()));
                        None
                    }
                },
                Err(e) => {
                    warnings.push(format!("failed to read {}: {e}", path.display()));
                    None
                }
            }
        };

        if let Some(val) = read_yaml("config.yml", &mut warnings) {
            cfg.apply_config_yaml(&val);
        }
        if let Some(val) = read_yaml("linking.yml", &mut warnings) {
            cfg.apply_linking_yaml(&val);
        }
        if let Some(val) = read_yaml("messages.yml", &mut warnings) {
            cfg.apply_messages_yaml(&val);
        }
        if let Some(val) = read_yaml("alerts.yml", &mut warnings) {
            cfg.apply_alerts_yaml(&val);
        }

        (cfg, warnings)
    }

    /// Parses `config.yml` YAML value into this config.
    pub fn apply_config_yaml(&mut self, value: &Value) {
        let Some(map) = value.as_mapping() else {
            return;
        };
        let get = |k: &str| map.get(Value::String(k.to_owned()));

        if let Some(s) = get("BotToken").and_then(Value::as_str) {
            self.bot_token = s.trim().to_owned();
        }
        if let Some(ch_map) = get("Channels").and_then(Value::as_mapping) {
            self.channels.clear();
            for (k, v) in ch_map {
                let Some(key) = k.as_str() else { continue };
                let id = match v {
                    Value::String(s) => s.trim().to_owned(),
                    Value::Number(n) => n.to_string(),
                    _ => continue,
                };
                if !id.is_empty() && id != "000000000000000000" {
                    self.channels.insert(key.to_owned(), id);
                }
            }
        }
        if let Some(v) = get("DiscordConsoleChannelId") {
            let id = match v {
                Value::String(s) => s.trim().to_owned(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            };
            self.console_channel_id = if id.is_empty() || id == "000000000000000000" {
                None
            } else {
                Some(id)
            };
        }
        if let Some(s) = get("DiscordInviteLink").and_then(Value::as_str) {
            self.invite_link = s.trim().to_owned();
        }
        if let Some(s) = get("Timezone").and_then(Value::as_str) {
            self.timezone = s.trim().to_owned();
        }
        if let Some(s) = get("AvatarUrl").and_then(Value::as_str) {
            self.avatar_url = s.trim().to_owned();
        }
        if let Some(b) = get("DiscordChatChannelConsoleCommandEnabled").and_then(Value::as_bool) {
            self.chat_console_command_enabled = b;
        }
        if let Some(s) = get("DiscordChatChannelConsoleCommandPrefix").and_then(Value::as_str) {
            self.chat_console_command_prefix = s.trim().to_owned();
        }
        if let Some(b) = get("DiscordChatChannelListCommandEnabled").and_then(Value::as_bool) {
            self.list_command_enabled = b;
        }
        if let Some(s) = get("DiscordChatChannelListCommandMessage").and_then(Value::as_str) {
            self.list_command_message = s.trim().to_owned();
        }
        if let Some(b) = get("DiscordConsoleChannelBlockBots").and_then(Value::as_bool) {
            self.console_block_bots = b;
        }
        if let Some(list) =
            get("DiscordConsoleChannelAllowedUsers").and_then(Value::as_sequence)
        {
            self.console_allowed_users = list
                .iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.trim().to_owned()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Some(list) = get("DiscordConsoleChannelBlacklistedCommands").and_then(Value::as_sequence)
        {
            self.console_command_blacklist = list
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_lowercase())
                .collect();
        }
        if let Some(list) =
            get("DiscordChatChannelConsoleCommandRolesAllowed").and_then(Value::as_sequence)
        {
            self.chat_console_roles_allowed = list
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_owned())
                .collect();
        }
        if let Some(list) =
            get("DiscordChatChannelConsoleCommandWhitelist").and_then(Value::as_sequence)
        {
            self.chat_console_whitelist = list
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_lowercase())
                .collect();
        }
        if let Some(b) =
            get("DiscordChatChannelConsoleCommandWhitelistActsAsBlacklist").and_then(Value::as_bool)
        {
            self.chat_console_whitelist_as_blacklist = b;
        }
        if let Some(level) = get("DebugLevel").and_then(Value::as_i64) {
            self.debug = level > 0;
        }
        if let Some(b) = get("DiscordLinkDmEnabled").and_then(Value::as_bool) {
            self.linking.dm_linking_enabled = b;
        }
        if let Some(n) = get("DiscordLinkCodeLength").and_then(Value::as_u64) {
            self.linking.code_length = usize::try_from(n).unwrap_or(4).clamp(4, 16);
        }
        if let Some(b) = get("DiscordLinkDigitsOnly").and_then(Value::as_bool) {
            self.linking.digits_only = b;
        }
        if let Some(b) = get("DiscordLinkIgnoreNonCodeDms").and_then(Value::as_bool) {
            self.linking.ignore_non_code_dms = b;
        }
    }

    /// Parses `linking.yml` YAML value into this config.
    pub fn apply_linking_yaml(&mut self, value: &Value) {
        let Some(root) = value.as_mapping() else {
            return;
        };
        if let Some(b) = root
            .get(Value::String("DM linking enabled".to_owned()))
            .and_then(Value::as_bool)
        {
            self.linking.dm_linking_enabled = b;
        }
        if let Some(n) = root
            .get(Value::String("Code length".to_owned()))
            .and_then(Value::as_u64)
        {
            self.linking.code_length = usize::try_from(n).unwrap_or(4).clamp(4, 16);
        }
        if let Some(b) = root
            .get(Value::String("Digits only".to_owned()))
            .and_then(Value::as_bool)
        {
            self.linking.digits_only = b;
        }
        if let Some(b) = root
            .get(Value::String("Ignore non-code DMs".to_owned()))
            .and_then(Value::as_bool)
        {
            self.linking.ignore_non_code_dms = b;
        }
        let Some(req) = root
            .get(Value::String("Require linked account to play".to_owned()))
            .and_then(Value::as_mapping)
        else {
            return;
        };
        let get = |k: &str| req.get(Value::String(k.to_owned()));

        if let Some(b) = get("Enabled").and_then(Value::as_bool) {
            self.linking.require_linked_to_play = b;
        }
        if let Some(list) = get("Bypass names").and_then(Value::as_sequence) {
            self.linking.bypass_names = list
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_owned())
                .collect();
        }
        if let Some(b) = get("Whitelisted players bypass check").and_then(Value::as_bool) {
            self.linking.whitelisted_bypass = b;
        }
        if let Some(b) = get("Must be in Discord server").and_then(Value::as_bool) {
            self.linking.must_be_in_server = b;
        }
        if let Some(s) = get("Not linked message").and_then(Value::as_str) {
            self.linking.not_linked_message = s.to_owned();
        }
        if let Some(msgs) = get("Messages").and_then(Value::as_mapping)
            && let Some(s) = msgs
                .get(Value::String("Kicked for unlinking".to_owned()))
                .and_then(Value::as_str)
        {
            self.linking.kicked_for_unlinking_message = s.to_owned();
        }
    }

    /// Parses `messages.yml` YAML value into this config.
    pub fn apply_messages_yaml(&mut self, value: &Value) {
        let Some(map) = value.as_mapping() else {
            return;
        };
        let get = |k: &str| map.get(Value::String(k.to_owned()));
        let set_str = |dst: &mut String, key: &str| {
            if let Some(s) = get(key).and_then(Value::as_str) {
                *dst = s.to_owned();
            }
        };

        set_str(
            &mut self.messages.discord_to_mc_format,
            "DiscordToMinecraftChatMessageFormat",
        );
        set_str(
            &mut self.messages.discord_to_mc_format_no_role,
            "DiscordToMinecraftChatMessageFormatNoRole",
        );
        set_str(
            &mut self.messages.discord_to_mc_reply_format,
            "DiscordToMinecraftMessageReplyFormat",
        );
        set_str(
            &mut self.messages.all_roles_separator,
            "DiscordToMinecraftAllRolesSeparator",
        );
        set_str(
            &mut self.messages.mc_to_discord_format,
            "MinecraftChatToDiscordMessageFormat",
        );
        set_str(
            &mut self.messages.mc_to_discord_format_no_group,
            "MinecraftChatToDiscordMessageFormatNoPrimaryGroup",
        );
        set_str(
            &mut self.messages.list_online_format,
            "DiscordChatChannelListCommandFormatOnlinePlayers",
        );
        set_str(
            &mut self.messages.list_no_online_format,
            "DiscordChatChannelListCommandFormatNoOnlinePlayers",
        );
        set_str(
            &mut self.messages.list_player_format,
            "DiscordChatChannelListCommandPlayerFormat",
        );
        set_str(
            &mut self.messages.list_separator,
            "DiscordChatChannelListCommandAllPlayersSeparator",
        );
        set_str(&mut self.messages.discord_command_format, "DiscordCommandFormat");
        set_str(
            &mut self.messages.server_startup_message,
            "DiscordChatChannelServerStartupMessage",
        );
        set_str(
            &mut self.messages.server_shutdown_message,
            "DiscordChatChannelServerShutdownMessage",
        );
        set_str(
            &mut self.messages.discord_account_linked,
            "DiscordAccountLinked",
        );
        set_str(&mut self.messages.unknown_code, "UnknownCode");
        set_str(
            &mut self.messages.console_command_blacklisted,
            "ConsoleCommandBlacklisted",
        );

        self.messages.join_message = EmbedTemplate::from_yaml(
            get("MinecraftPlayerJoinMessage"),
            self.messages.join_message.clone(),
        );
        self.messages.first_join_message = EmbedTemplate::from_yaml(
            get("MinecraftPlayerFirstJoinMessage"),
            self.messages.first_join_message.clone(),
        );
        self.messages.leave_message = EmbedTemplate::from_yaml(
            get("MinecraftPlayerLeaveMessage"),
            self.messages.leave_message.clone(),
        );
        self.messages.death_message = EmbedTemplate::from_yaml(
            get("MinecraftPlayerDeathMessage"),
            self.messages.death_message.clone(),
        );
        self.messages.advancement_message = EmbedTemplate::from_yaml(
            get("MinecraftPlayerAchievementMessage"),
            self.messages.advancement_message.clone(),
        );
    }

    /// Parses `alerts.yml` YAML value into this config.
    pub fn apply_alerts_yaml(&mut self, value: &Value) {
        let Some(map) = value.as_mapping() else {
            return;
        };
        let Some(seq) = map
            .get(Value::String("Alerts".to_owned()))
            .and_then(Value::as_sequence)
        else {
            self.alerts.clear();
            return;
        };

        self.alerts = seq
            .iter()
            .filter_map(|item| {
                let m = item.as_mapping()?;
                let g = |k: &str| m.get(Value::String(k.to_owned()));
                let trigger = g("Trigger").and_then(Value::as_str)?.trim().to_owned();
                let channel = g("Channel")
                    .and_then(Value::as_str)
                    .unwrap_or("global")
                    .trim()
                    .to_owned();
                let content = g("Content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let embed_map = g("Embed").and_then(Value::as_mapping);
                let eg = |k: &str| embed_map.and_then(|em| em.get(Value::String(k.to_owned())));
                let embed_enabled = eg("Enabled").and_then(Value::as_bool).unwrap_or(true);
                let embed_color = parse_color(eg("Color"), 0x5865F2);
                let embed_author = eg("Author")
                    .and_then(Value::as_mapping)
                    .and_then(|a| a.get(Value::String("Name".to_owned())))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let embed_description = eg("Description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let enabled = g("Enabled").and_then(Value::as_bool).unwrap_or(true);

                Some(AlertRule {
                    trigger,
                    channel,
                    content,
                    embed_enabled,
                    embed_color,
                    embed_author,
                    embed_description,
                    enabled,
                })
            })
            .collect();
    }

    /// Formats a Minecraft -> Discord chat message using configured templates.
    pub fn format_mc_to_discord(
        &self,
        username: &str,
        display_name: &str,
        primary_group: Option<&str>,
        world: &str,
        message: &str,
    ) -> String {
        let template = match primary_group.filter(|g| !g.trim().is_empty()) {
            Some(_) => &self.messages.mc_to_discord_format,
            None => &self.messages.mc_to_discord_format_no_group,
        };
        template
            .replace("%primarygroup%", primary_group.unwrap_or(""))
            .replace("%username%", &escape_discord_md(username))
            .replace("%displayname%", &escape_discord_md(display_name))
            .replace("%usernamenoescapes%", username)
            .replace("%displaynamenoescapes%", display_name)
            .replace("%world%", world)
            .replace("%message%", message)
    }

    /// Formats a Discord -> Minecraft chat message using configured templates.
    #[allow(clippy::too_many_arguments)]
    pub fn format_discord_to_mc(
        &self,
        author_name: &str,
        username: &str,
        user_id: &str,
        channel_name: &str,
        top_role: Option<&str>,
        reply_to_name: Option<&str>,
        message: &str,
    ) -> String {
        let reply = match reply_to_name.filter(|s| !s.is_empty()) {
            Some(target) => self
                .messages
                .discord_to_mc_reply_format
                .replace("%name%", target)
                .replace("%username%", target),
            None => String::new(),
        };
        let template = match top_role.filter(|r| !r.is_empty()) {
            Some(_) => &self.messages.discord_to_mc_format,
            None => &self.messages.discord_to_mc_format_no_role,
        };
        let role = top_role.unwrap_or("");
        let role_initial = role.chars().next().map(|c| c.to_string()).unwrap_or_default();
        template
            .replace("%allroles%", role)
            .replace("%toprole%", role)
            .replace("%toprolealias%", role)
            .replace("%toproleinitial%", &role_initial)
            .replace("%toprolecolor%", "&b")
            .replace("%name%", author_name)
            .replace("%username%", username)
            .replace("%userid%", user_id)
            .replace("%channelname%", channel_name)
            .replace("%reply%", &reply)
            .replace("%message%", message)
    }

    /// Renders an embed template with placeholder substitution.
    pub fn render_embed_text(template: &str, replacements: &[(&str, &str)]) -> String {
        let mut out = template.to_owned();
        for (k, v) in replacements {
            out = out.replace(k, v);
        }
        out
    }

    /// Resolves avatar URL for a player.
    ///
    /// Uses `mc-heads.net` by default because offline-mode UUIDs (v3) return HTTP 404 on
    /// `crafatar.com`, which breaks Discord embed icons or triggers validation warnings.
    pub fn player_avatar_url(&self, username: &str, uuid: &str) -> String {
        let base = if self.avatar_url.trim().is_empty() {
            "https://mc-heads.net/avatar/{username}/{size}"
        } else {
            self.avatar_url.as_str()
        };
        base.replace("{username}", username)
            .replace("{uuid}", uuid)
            .replace("{uuid-nodashes}", &uuid.replace('-', ""))
            .replace("{size}", "128")
    }
}

/// Escapes common Discord markdown characters in player names.
pub fn escape_discord_md(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '_' | '*' | '~' | '`' | '|') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Extracts plain text from a Minecraft JSON text component string (or returns raw text).
pub fn extract_plain_text(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return trimmed.to_owned();
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let mut buf = String::new();
        collect_json_text(&val, &mut buf);
        let cleaned = buf.trim().to_owned();
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    // Never leak raw Minecraft JSON text components to Discord chat/embeds.
    String::new()
}

/// Extracts a clean human-readable advancement title from a `chat.type.advancement.*` JSON component,
/// falling back to a humanized form of `adv_key` (never returning raw JSON).
pub fn extract_advancement_title(raw: &str, adv_key: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(obj) = val.as_object()
        && let Some(key) = obj.get("translate").and_then(serde_json::Value::as_str)
        && key.starts_with("chat.type.advancement.")
        && let Some(with) = obj.get("with").and_then(serde_json::Value::as_array)
        && let Some(badge) = with.get(1)
    {
        let mut buf = String::new();
        collect_json_text(badge, &mut buf);
        let cleaned = buf
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim()
            .to_owned();
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    let plain = extract_plain_text(trimmed);
    if !plain.is_empty() {
        return plain;
    }
    humanize_key(adv_key)
}

fn humanize_key(raw: &str) -> String {
    let stripped = raw.split_once(':').map_or(raw, |(_, rest)| rest);
    let tail = stripped.rsplit('/').next().unwrap_or(stripped);
    let tail = tail.trim_end_matches(".title");
    let segment = tail.rsplit('.').next().unwrap_or(tail);
    segment
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn format_translate_pattern(pattern: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(pattern.len() + args.len() * 8);
    let bytes = pattern.as_bytes();
    let mut i = 0;
    let mut next_arg = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'%' {
                out.push('%');
                i += 2;
                continue;
            }
            if bytes[i + 1] == b's' {
                if let Some(arg) = args.get(next_arg) {
                    out.push_str(arg);
                }
                next_arg += 1;
                i += 2;
                continue;
            }
            if let Some(pos) = pattern[i + 1..].find("$s")
                && pos > 0
                && pattern[i + 1..i + 1 + pos].bytes().all(|b| b.is_ascii_digit())
                && let Ok(idx) = pattern[i + 1..i + 1 + pos].parse::<usize>()
                && idx > 0
            {
                if let Some(arg) = args.get(idx - 1) {
                    out.push_str(arg);
                }
                i += 1 + pos + 2;
                continue;
            }
        }
        let ch = pattern[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn translate_fallback_pattern(key: &str) -> Option<&'static str> {
    Some(match key {
        "chat.square_brackets" => "[%s]",
        "chat.type.advancement.task" => "%s has made the advancement %s",
        "chat.type.advancement.goal" => "%s has reached the goal %s",
        "chat.type.advancement.challenge" => "%s has completed the challenge %s",
        "multiplayer.player.joined" => "%s joined the game",
        "multiplayer.player.left" => "%s left the game",
        "death.attack.generic" => "%s died",
        "death.attack.mob" => "%s was slain by %s",
        "death.attack.player" => "%s was slain by %s",
        "death.attack.fall" => "%s hit the ground too hard",
        "death.attack.lava" => "%s tried to swim in lava",
        "death.attack.drown" => "%s drowned",
        "death.attack.outOfWorld" => "%s fell out of the world",
        "death.attack.inFire" => "%s went up in flames",
        "death.attack.onFire" => "%s burned to death",
        "death.attack.explosion" => "%s blew up",
        "death.attack.explosion.player" => "%s was blown up by %s",
        "death.attack.arrow" => "%s was shot by %s",
        "death.attack.starve" => "%s starved to death",
        "death.attack.cramming" => "%s was squished too much",
        "death.attack.cactus" => "%s was pricked to death",
        "death.attack.inWall" => "%s suffocated in a wall",
        "death.attack.wither" => "%s withered away",
        "death.attack.magic" => "%s was killed by magic",
        "death.attack.anvil" => "%s was squashed by a falling anvil",
        "death.attack.lightningBolt" => "%s was struck by lightning",
        _ => return None,
    })
}

fn collect_json_text(val: &serde_json::Value, out: &mut String) {
    match val {
        serde_json::Value::String(s) => out.push_str(s),
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_json_text(item, out);
            }
        }
        serde_json::Value::Object(obj) => {
            if let Some(t) = obj.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(t);
            } else if let Some(key) = obj.get("translate").and_then(serde_json::Value::as_str) {
                let args: Vec<String> = obj
                    .get("with")
                    .and_then(serde_json::Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|item| {
                                let mut s = String::new();
                                collect_json_text(item, &mut s);
                                s
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(pat) = obj
                    .get("fallback")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| translate_fallback_pattern(key))
                {
                    out.push_str(&format_translate_pattern(pat, &args));
                } else {
                    out.push_str(&humanize_key(key));
                    if !args.is_empty() {
                        out.push_str(" (");
                        out.push_str(&args.join(", "));
                        out.push(')');
                    }
                }
            }
            if let Some(extra) = obj.get("extra") {
                collect_json_text(extra, out);
            }
        }
        _ => {}
    }
}
