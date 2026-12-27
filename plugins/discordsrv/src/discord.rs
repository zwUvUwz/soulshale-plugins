//! Async Discord REST (`reqwest` rustls) + Discord Gateway WebSocket v10
//! (`tokio-tungstenite`) client running on a dedicated Tokio thread.
//!
//! Operates gracefully in offline mode when `BotToken` is empty or a placeholder.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::config::{DiscordSrvConfig, EmbedTemplate};
use crate::store::LinkStore;

const DISCORD_API_BASE: &str = "https://discord.com/api/v10";
const DISCORD_GATEWAY_URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";

/// Discord Gateway connection intents bitmask:
/// `GUILDS (1<<0) | GUILD_MESSAGES (1<<9) | DIRECT_MESSAGES (1<<12) | MESSAGE_CONTENT (1<<15)`.
pub const GATEWAY_INTENTS: u64 = (1 << 0) | (1 << 9) | (1 << 12) | (1 << 15);

/// Connection lifecycle state reported by `/dsrv status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ConnectionState {
    /// Disabled / no valid bot token configured.
    Offline = 0,
    /// Connecting to Discord Gateway v10.
    Connecting = 1,
    /// Connected and receiving Gateway events.
    Connected = 2,
    /// Disconnected and waiting to reconnect.
    Reconnecting = 3,
    /// Stopped during plugin disable.
    Stopped = 4,
}

impl ConnectionState {
    /// Converts from atomic byte representation.
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Connecting,
            2 => Self::Connected,
            3 => Self::Reconnecting,
            4 => Self::Stopped,
            _ => Self::Offline,
        }
    }

    /// Human-readable status label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Offline => "OFFLINE (no token)",
            Self::Connecting => "CONNECTING",
            Self::Connected => "CONNECTED",
            Self::Reconnecting => "RECONNECTING",
            Self::Stopped => "STOPPED",
        }
    }
}

/// Outbound job dispatched to the async Discord worker thread.
#[derive(Clone, Debug)]
pub enum OutboundJob {
    /// Sends a plain text message to a Discord channel snowflake ID.
    PlainMessage {
        /// Discord channel snowflake ID.
        channel_id: String,
        /// Message text content.
        content: String,
    },
    /// Sends a message with an optional embed to a Discord channel snowflake ID.
    EmbedMessage {
        /// Discord channel snowflake ID.
        channel_id: String,
        /// Optional plain content alongside the embed.
        content: Option<String>,
        /// JSON embed payload matching Discord REST API v10.
        embed: Value,
    },
    /// Graceful shutdown signal.
    Shutdown,
}

/// Minimal parsed representation of a Discord Gateway payload.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GatewayPayload {
    /// Gateway opcode (`0` = Dispatch, `1` = Heartbeat, `2` = Identify, `10` = Hello, `11` = Heartbeat ACK).
    pub op: u64,
    /// Event payload (`d`).
    #[serde(default)]
    pub d: Value,
    /// Sequence number (`s`).
    #[serde(default)]
    pub s: Option<u64>,
    /// Event name (`t`, e.g. `"READY"`, `"MESSAGE_CREATE"`).
    #[serde(default)]
    pub t: Option<String>,
}

/// Parsed subset of a Discord `MESSAGE_CREATE` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingDiscordMessage {
    /// Channel snowflake ID.
    pub channel_id: String,
    /// Guild ID if sent in a guild channel (`None` for DMs).
    pub guild_id: Option<String>,
    /// Author user ID.
    pub author_id: String,
    /// Author username.
    pub author_username: String,
    /// Author display name (global_name or nickname or username).
    pub author_display_name: String,
    /// Whether the author is a bot account.
    pub author_is_bot: bool,
    /// Raw message content.
    pub content: String,
    /// Referenced message author name when replying.
    pub reply_to_name: Option<String>,
}

/// Parses a raw JSON text frame into a [`GatewayPayload`].
pub fn parse_gateway_payload(raw: &str) -> Result<GatewayPayload, serde_json::Error> {
    serde_json::from_str(raw)
}

/// Extracts an [`IncomingDiscordMessage`] from a `MESSAGE_CREATE` payload's `d` field.
pub fn parse_message_create(data: &Value) -> Option<IncomingDiscordMessage> {
    let channel_id = data.get("channel_id")?.as_str()?.to_owned();
    let guild_id = data
        .get("guild_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let author = data.get("author")?;
    let author_id = author.get("id")?.as_str()?.to_owned();
    let author_username = author
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    let member_nick = data
        .get("member")
        .and_then(|m| m.get("nick"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let global_name = author
        .get("global_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let author_display_name = member_nick
        .or(global_name)
        .unwrap_or(&author_username)
        .to_owned();
    let author_is_bot = author.get("bot").and_then(Value::as_bool).unwrap_or(false);
    let content = data
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let reply_to_name = data
        .get("referenced_message")
        .and_then(|r| r.get("author"))
        .and_then(|a| {
            a.get("global_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| a.get("username").and_then(Value::as_str))
        })
        .map(str::to_owned);

    Some(IncomingDiscordMessage {
        channel_id,
        guild_id,
        author_id,
        author_username,
        author_display_name,
        author_is_bot,
        content,
        reply_to_name,
    })
}

/// Builds a Discord REST v10 embed JSON object from an [`EmbedTemplate`].
///
/// Guarantees every emitted embed conforms strictly to Discord REST v10 validation rules
/// (non-empty content/author/title/description, valid HTTPS URLs, field length caps) so
/// malformed payloads never return HTTP 400 Bad Request.
pub fn build_embed_json(template: &EmbedTemplate, replacements: &[(&str, &str)]) -> Value {
    let mut embed = json!({
        "color": template.color & 0xFF_FFFF,
    });
    let author_name = DiscordSrvConfig::render_embed_text(&template.author_name, replacements);
    if !author_name.trim().is_empty() {
        let icon = DiscordSrvConfig::render_embed_text(&template.author_icon_url, replacements);
        let mut author = json!({ "name": truncate_discord(author_name.trim(), 256) });
        if is_valid_http_url(&icon) {
            author["icon_url"] = Value::String(icon.trim().to_owned());
        }
        embed["author"] = author;
    }
    let title = DiscordSrvConfig::render_embed_text(&template.title, replacements);
    if !title.trim().is_empty() {
        embed["title"] = Value::String(truncate_discord(title.trim(), 256));
    }
    let desc = DiscordSrvConfig::render_embed_text(&template.description, replacements);
    if !desc.trim().is_empty() {
        embed["description"] = Value::String(truncate_discord(desc.trim(), 4096));
    }
    let footer = DiscordSrvConfig::render_embed_text(&template.footer_text, replacements);
    if !footer.trim().is_empty() {
        embed["footer"] = json!({ "text": truncate_discord(footer.trim(), 2048) });
    }
    if template.timestamp {
        embed["timestamp"] = Value::String(Utc::now().to_rfc3339());
    }
    embed
}

/// Returns `true` when `url` is a valid non-empty HTTP/HTTPS URL with no whitespace.
pub fn is_valid_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && trimmed.len() > 10
        && !trimmed.chars().any(char::is_whitespace)
}

/// Converts Discord shortcode emojis like `:white_check_mark:` and `:octagonal_sign:`
/// into real Unicode emojis and builds a clean lifecycle embed payload.
pub fn build_lifecycle_embed(message: &str, color: u32) -> Value {
    let text = message
        .replace(":white_check_mark:", "✅")
        .replace(":octagonal_sign:", "🛑")
        .replace(":stop_sign:", "🛑")
        .trim()
        .to_owned();
    json!({
        "color": color & 0xFF_FFFF,
        "description": truncate_discord(&text, 4096),
    })
}

/// Sanitizes an embed JSON object before sending to Discord REST API v10 to avoid HTTP 400.
/// Returns `false` if the embed has no visible fields left at all.
pub fn sanitize_embed_payload(embed: &mut Value) -> bool {
    let Some(obj) = embed.as_object_mut() else {
        return false;
    };
    if let Some(author) = obj.get_mut("author").and_then(Value::as_object_mut) {
        let name_ok = author
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !name_ok {
            obj.remove("author");
        } else if let Some(icon) = author.get("icon_url").and_then(Value::as_str)
            && !is_valid_http_url(icon)
        {
            author.remove("icon_url");
        }
    }
    if obj
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().is_empty())
    {
        obj.remove("title");
    }
    if obj
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().is_empty())
    {
        obj.remove("description");
    }
    obj.contains_key("author")
        || obj.contains_key("title")
        || obj.contains_key("description")
        || obj.contains_key("fields")
        || obj.contains_key("image")
        || obj.contains_key("thumbnail")
}

/// Builds the Gateway `IDENTIFY` (op 2) JSON payload.
pub fn build_identify_payload(token: &str) -> Value {
    json!({
        "op": 2,
        "d": {
            "token": token,
            "intents": GATEWAY_INTENTS,
            "properties": {
                "os": std::env::consts::OS,
                "browser": "soulshale-discordsrv",
                "device": "soulshale-discordsrv"
            }
        }
    })
}

/// Handle to the background Discord REST + Gateway worker thread.
pub struct DiscordBridge {
    state: Arc<AtomicU8>,
    shutdown: Arc<AtomicBool>,
    bot_username: Arc<RwLock<Option<String>>>,
    tx: Mutex<Option<mpsc::UnboundedSender<OutboundJob>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for DiscordBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiscordBridge")
            .field("state", &self.connection_state())
            .field("bot_username", &self.bot_username())
            .finish()
    }
}

impl DiscordBridge {
    /// Starts the async Discord worker thread if a live token is configured,
    /// otherwise stays gracefully in `ConnectionState::Offline`.
    pub fn start(config: Arc<RwLock<Arc<DiscordSrvConfig>>>, store: Arc<LinkStore>) -> Self {
        let state = Arc::new(AtomicU8::new(ConnectionState::Offline as u8));
        let shutdown = Arc::new(AtomicBool::new(false));
        let bot_username = Arc::new(RwLock::new(None));

        let live = config.read().has_live_token();
        if !live {
            return Self {
                state,
                shutdown,
                bot_username,
                tx: Mutex::new(None),
                worker: Mutex::new(None),
            };
        }

        let (tx, rx) = mpsc::unbounded_channel();
        let state_bg = Arc::clone(&state);
        let shutdown_bg = Arc::clone(&shutdown);
        let bot_user_bg = Arc::clone(&bot_username);

        let handle = thread::Builder::new()
            .name("discordsrv-io".to_owned())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                else {
                    soulshale_plugin::warn!("discordsrv: failed to start Tokio runtime");
                    state_bg.store(ConnectionState::Offline as u8, Ordering::Relaxed);
                    return;
                };
                rt.block_on(async move {
                    run_discord_worker(config, store, rx, state_bg, shutdown_bg, bot_user_bg).await;
                });
            })
            .ok();

        if handle.is_none() {
            return Self {
                state,
                shutdown,
                bot_username,
                tx: Mutex::new(None),
                worker: Mutex::new(None),
            };
        }

        Self {
            state,
            shutdown,
            bot_username,
            tx: Mutex::new(Some(tx)),
            worker: Mutex::new(handle),
        }
    }

    /// Current connection lifecycle state.
    pub fn connection_state(&self) -> ConnectionState {
        ConnectionState::from_u8(self.state.load(Ordering::Relaxed))
    }

    /// Authenticated bot username reported by Gateway `READY`, if connected.
    pub fn bot_username(&self) -> Option<String> {
        self.bot_username.read().clone()
    }

    /// Queues a plain message to be sent asynchronously to `channel_id`.
    pub fn send_plain(&self, channel_id: impl Into<String>, content: impl Into<String>) -> bool {
        let Some(tx) = self.tx.lock().clone() else {
            return false;
        };
        tx.send(OutboundJob::PlainMessage {
            channel_id: channel_id.into(),
            content: content.into(),
        })
        .is_ok()
    }

    /// Queues an embed message to be sent asynchronously to `channel_id`.
    pub fn send_embed(
        &self,
        channel_id: impl Into<String>,
        content: Option<String>,
        embed: Value,
    ) -> bool {
        let Some(tx) = self.tx.lock().clone() else {
            return false;
        };
        tx.send(OutboundJob::EmbedMessage {
            channel_id: channel_id.into(),
            content,
            embed,
        })
        .is_ok()
    }

    /// Signals shutdown and joins the worker thread cleanly.
    pub fn stop(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(tx) = self.tx.lock().take() {
            let _ = tx.send(OutboundJob::Shutdown);
        }
        if let Some(handle) = self.worker.lock().take() {
            let _ = handle.join();
        }
        self.state
            .store(ConnectionState::Stopped as u8, Ordering::Relaxed);
    }
}

async fn run_discord_worker(
    config: Arc<RwLock<Arc<DiscordSrvConfig>>>,
    store: Arc<LinkStore>,
    mut rx: mpsc::UnboundedReceiver<OutboundJob>,
    state: Arc<AtomicU8>,
    shutdown: Arc<AtomicBool>,
    bot_username: Arc<RwLock<Option<String>>>,
) {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            soulshale_plugin::warn!("discordsrv: HTTP client init failed: {e}");
            state.store(ConnectionState::Offline as u8, Ordering::Relaxed);
            return;
        }
    };

    // Outbound REST sender task.
    let cfg_rest = Arc::clone(&config);
    let client_rest = client.clone();
    let rest_task = tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            match job {
                OutboundJob::Shutdown => break,
                OutboundJob::PlainMessage {
                    channel_id,
                    content,
                } => {
                    let token = cfg_rest.read().bot_token.clone();
                    let trimmed = content.trim();
                    if token.trim().is_empty() || trimmed.is_empty() {
                        continue;
                    }
                    let payload = json!({
                        "content": truncate_discord(trimmed, 2000),
                        "allowed_mentions": { "parse": [] }
                    });
                    post_channel_message(&client_rest, &token, &channel_id, &payload).await;
                }
                OutboundJob::EmbedMessage {
                    channel_id,
                    content,
                    mut embed,
                } => {
                    let token = cfg_rest.read().bot_token.clone();
                    if token.trim().is_empty() {
                        continue;
                    }
                    let has_embed = sanitize_embed_payload(&mut embed);
                    let content_opt = content
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty());
                    if !has_embed && content_opt.is_none() {
                        continue;
                    }
                    let mut payload = json!({
                        "allowed_mentions": { "parse": [] }
                    });
                    if has_embed {
                        payload["embeds"] = json!([embed]);
                    }
                    if let Some(c) = content_opt {
                        payload["content"] = Value::String(truncate_discord(&c, 2000));
                    }
                    post_channel_message(&client_rest, &token, &channel_id, &payload).await;
                }
            }
        }
    });

    // Gateway WebSocket reconnect loop.
    let mut backoff_secs = 2u64;
    while !shutdown.load(Ordering::Relaxed) {
        let token = config.read().bot_token.clone();
        if !config.read().has_live_token() {
            state.store(ConnectionState::Offline as u8, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        }

        state.store(ConnectionState::Connecting as u8, Ordering::Relaxed);
        match connect_and_pump_gateway(&token, &config, &store, &client, &state, &shutdown, &bot_username).await {
            Ok(()) => backoff_secs = 2,
            Err(err) => {
                if !shutdown.load(Ordering::Relaxed) {
                    soulshale_plugin::warn!("discordsrv: gateway disconnected: {err}");
                }
                state.store(ConnectionState::Reconnecting as u8, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                backoff_secs = (backoff_secs * 2).min(60);
            }
        }
    }

    rest_task.abort();
    state.store(ConnectionState::Stopped as u8, Ordering::Relaxed);
}

async fn connect_and_pump_gateway(
    token: &str,
    config: &Arc<RwLock<Arc<DiscordSrvConfig>>>,
    store: &Arc<LinkStore>,
    client: &reqwest::Client,
    state: &Arc<AtomicU8>,
    shutdown: &Arc<AtomicBool>,
    bot_username: &Arc<RwLock<Option<String>>>,
) -> Result<(), String> {
    let (ws_stream, _) = connect_async(DISCORD_GATEWAY_URL)
        .await
        .map_err(|e| format!("websocket connect error: {e}"))?;
    let (mut write, mut read) = ws_stream.split();

    let mut heartbeat_interval_ms = 41_250u64;
    let mut last_seq: Option<u64> = None;
    let mut heartbeat = tokio::time::interval(Duration::from_millis(heartbeat_interval_ms));
    // Skip immediate first tick.
    heartbeat.tick().await;
    let mut identified = false;

    loop {
        if shutdown.load(Ordering::Relaxed) {
            let _ = write.send(WsMessage::Close(None)).await;
            return Ok(());
        }

        tokio::select! {
            _ = heartbeat.tick() => {
                let hb = json!({ "op": 1, "d": last_seq });
                write.send(WsMessage::Text(hb.to_string()))
                    .await
                    .map_err(|e| format!("heartbeat send failed: {e}"))?;
            }
            frame = read.next() => {
                let Some(frame) = frame else {
                    return Err("gateway stream closed".to_owned());
                };
                let msg = frame.map_err(|e| format!("gateway read error: {e}"))?;
                let WsMessage::Text(text) = msg else {
                    if matches!(msg, WsMessage::Close(_)) {
                        return Err("gateway sent close frame".to_owned());
                    }
                    continue;
                };

                let Ok(payload) = parse_gateway_payload(&text) else {
                    continue;
                };
                if let Some(seq) = payload.s {
                    last_seq = Some(seq);
                }

                match payload.op {
                    // Hello -> start heartbeat & send Identify.
                    10 => {
                        if let Some(ms) = payload.d.get("heartbeat_interval").and_then(Value::as_u64) {
                            heartbeat_interval_ms = ms.max(1000);
                            heartbeat = tokio::time::interval(Duration::from_millis(heartbeat_interval_ms));
                            heartbeat.tick().await;
                        }
                        if !identified {
                            let identify = build_identify_payload(token);
                            write.send(WsMessage::Text(identify.to_string()))
                                .await
                                .map_err(|e| format!("identify send failed: {e}"))?;
                            identified = true;
                        }
                    }
                    // Heartbeat requested immediately by Discord.
                    1 => {
                        let hb = json!({ "op": 1, "d": last_seq });
                        write.send(WsMessage::Text(hb.to_string()))
                            .await
                            .map_err(|e| format!("immediate heartbeat failed: {e}"))?;
                    }
                    // Reconnect requested.
                    7 => return Err("server requested reconnect".to_owned()),
                    // Invalid session.
                    9 => return Err("invalid session".to_owned()),
                    // Dispatch event.
                    0 => {
                        match payload.t.as_deref() {
                            Some("READY") => {
                                state.store(ConnectionState::Connected as u8, Ordering::Relaxed);
                                if let Some(name) = payload
                                    .d
                                    .get("user")
                                    .and_then(|u| u.get("username"))
                                    .and_then(Value::as_str)
                                {
                                    *bot_username.write() = Some(name.to_owned());
                                    soulshale_plugin::info!("discordsrv: connected as {name}");
                                }
                            }
                            Some("MESSAGE_CREATE") => {
                                if let Some(incoming) = parse_message_create(&payload.d) {
                                    handle_incoming_message(config, store, client, token, &incoming).await;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

async fn handle_incoming_message(
    config: &Arc<RwLock<Arc<DiscordSrvConfig>>>,
    store: &Arc<LinkStore>,
    client: &reqwest::Client,
    token: &str,
    msg: &IncomingDiscordMessage,
) {
    let cfg = Arc::clone(&*config.read());
    if msg.author_is_bot && cfg.console_block_bots {
        return;
    }

    // DM linking code redemption (4 digits).
    let trimmed = msg.content.trim();
    if msg.guild_id.is_none()
        && trimmed.len() == 4
        && trimmed.chars().all(|c| c.is_ascii_digit())
    {
        match store.redeem_pending_code(trimmed, &msg.author_id) {
            Ok(Some(pending)) => {
                let reply = cfg
                    .messages
                    .discord_account_linked
                    .replace("%name%", &pending.player_name)
                    .replace("%displayname%", &pending.player_name)
                    .replace("%uuid%", &pending.mc_uuid)
                    .replace("%mention%", &format!("<@{}>", msg.author_id));
                let payload = json!({ "content": reply });
                post_channel_message(client, token, &msg.channel_id, &payload).await;
            }
            Ok(None) => {
                let reply = cfg.messages.unknown_code.replace("%code%", trimmed);
                let payload = json!({ "content": reply });
                post_channel_message(client, token, &msg.channel_id, &payload).await;
            }
            Err(e) => {
                soulshale_plugin::warn!("discordsrv: failed to redeem link code: {e}");
            }
        }
        return;
    }

    // Optional console channel command relay.
    if cfg.is_console_channel(&msg.channel_id) {
        let cmd = trimmed.trim_start_matches('/').trim();
        if cmd.is_empty() {
            return;
        }
        let base_cmd = cmd.split_whitespace().next().unwrap_or("").to_lowercase();
        if cfg.console_command_blacklist.iter().any(|b| b == &base_cmd) {
            let reply_text = cfg
                .messages
                .console_command_blacklisted
                .replace("%command%", &base_cmd);
            let reply = json!({
                "content": reply_text
            });
            post_channel_message(client, token, &msg.channel_id, &reply).await;
            return;
        }
        if let Err(e) = soulshale_plugin::run_console(cmd) {
            soulshale_plugin::warn!("discordsrv: console command failed ({base_cmd}): {e}");
        }
        return;
    }

    // Configured chat channel relay & playerlist trigger.
    if let Some(logical_name) = cfg.is_chat_channel(&msg.channel_id) {
        if cfg.list_command_enabled
            && !cfg.list_command_message.is_empty()
            && trimmed.eq_ignore_ascii_case(&cfg.list_command_message)
        {
            let players = soulshale_plugin::Player::online().unwrap_or_default();
            let reply = if players.is_empty() {
                cfg.messages.list_no_online_format.clone()
            } else {
                let names: Vec<String> = players
                    .iter()
                    .filter_map(|p| p.name().ok())
                    .map(|n| cfg.messages.list_player_format.replace("%displayname%", &n).replace("%username%", &n))
                    .collect();
                let header = cfg
                    .messages
                    .list_online_format
                    .replace("%playercount%", &players.len().to_string());
                format!("{header}\n{}", names.join(&cfg.messages.list_separator))
            };
            let payload = json!({ "content": truncate_discord(&reply, 2000) });
            post_channel_message(client, token, &msg.channel_id, &payload).await;
            return;
        }

        if trimmed.is_empty() {
            return;
        }
        let formatted = cfg.format_discord_to_mc(
            &msg.author_display_name,
            &msg.author_username,
            &msg.author_id,
            &logical_name,
            None,
            msg.reply_to_name.as_deref(),
            trimmed,
        );
        let rendered = soulshale_plugin::Text::mini(&corelib_api::color::to_minimessage(
            &formatted,
            &corelib_api::color::ColorOptions::default(),
        ));
        let _ = soulshale_plugin::server::broadcast(rendered);
    }
}

async fn post_channel_message(
    client: &reqwest::Client,
    token: &str,
    channel_id: &str,
    payload: &Value,
) {
    let url = format!("{DISCORD_API_BASE}/channels/{channel_id}/messages");
    match client
        .post(&url)
        .header("Authorization", format!("Bot {token}"))
        .json(payload)
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {}
        // Use `Content-Type: application/json` explicitly and log Discord's error body
        // cleanly (never logging the bot token).
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let body_short = truncate_discord(&body, 300);
            soulshale_plugin::warn!(
                "discordsrv: REST send to channel {channel_id} returned HTTP {status}: {body_short}"
            );
        }
        Err(e) => {
            soulshale_plugin::warn!("discordsrv: REST send error to channel {channel_id}: {e}");
        }
    }
}

fn truncate_discord(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    text.chars().take(max_chars).collect()
}
