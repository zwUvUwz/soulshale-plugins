//! `discordsrv` — 1:1 native Rust port of `DiscordSRV` for Soulshale.
//!
//! Features:
//! - YAML parity loading `../DiscordSRV/{config.yml, linking.yml, messages.yml, alerts.yml}`
//!   (fallback `plugins/discordsrv/`). Real `BotToken` is always masked in logs/status.
//! - SQLite WAL account linking (`discordsrv_links.db`) + read-only `accounts.aof` import.
//! - Real async Discord REST (`reqwest` rustls) + Gateway WebSocket v10 (`tokio-tungstenite`)
//!   with graceful offline mode when token is unset or a placeholder.
//! - Relays `PlayerJoin`, `PlayerLeave`, `PlayerDeath`, `PlayerAdvancementDone`, `PlayerChat`,
//!   plus server start/stop lifecycle notices.
//! - Registers `/dsrv`, `/discordsrv`, `/discord`, `/link`, `/unlink` with `permcore` metadata.

pub mod commands;
pub mod config;
pub mod discord;
pub mod store;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::prelude::*;
use uuid::Uuid as StdUuid;

use crate::config::{DiscordSrvConfig, extract_plain_text};
use crate::discord::{DiscordBridge, build_embed_json};
use crate::store::LinkStore;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "discordsrv";

fn std_uuid_str(raw: Uuid) -> String {
    StdUuid::from_bytes(uuid_to_bytes(raw))
        .hyphenated()
        .to_string()
}

fn player_world_name(raw: Uuid) -> String {
    let Ok(pos) = Player::new(raw).position() else {
        return "world".to_owned();
    };
    let mut name = String::new();
    let _ = World(pos.world).info(|info| {
        // SAFETY: `info.folder` is valid for the duration of `World::info`.
        if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
            && !folder.is_empty()
        {
            name = folder.to_owned();
        }
    });
    if name.is_empty() {
        "world".to_owned()
    } else {
        name
    }
}

/// Main concurrent plugin state for `discordsrv`.
#[derive(Debug)]
pub struct DiscordSrv {
    data_dir: PathBuf,
    config: Arc<RwLock<Arc<DiscordSrvConfig>>>,
    store: Arc<LinkStore>,
    bridge: DiscordBridge,
}

impl DiscordSrv {
    /// Returns a cheap snapshot of the active configuration.
    pub fn config(&self) -> Arc<DiscordSrvConfig> {
        Arc::clone(&*self.config.read())
    }

    /// Returns the account linking SQLite store.
    pub fn store(&self) -> &Arc<LinkStore> {
        &self.store
    }

    /// Returns the background Discord REST + Gateway bridge.
    pub fn bridge(&self) -> &DiscordBridge {
        &self.bridge
    }

    /// Hot-reloads YAML configuration files from disk.
    pub fn reload_config(&self) -> (Arc<DiscordSrvConfig>, Vec<String>) {
        let (cfg, warnings) = DiscordSrvConfig::load_from_data_dir(&self.data_dir);
        let arc = Arc::new(cfg);
        *self.config.write() = Arc::clone(&arc);
        (arc, warnings)
    }

    fn send_template_event(
        &self,
        logical_channel: &str,
        template: &crate::config::EmbedTemplate,
        replacements: &[(&str, &str)],
    ) {
        if !template.enabled {
            return;
        }
        let cfg = self.config();
        let Some(channel_id) = cfg.resolve_channel_id(logical_channel) else {
            return;
        };
        let content = {
            let rendered = DiscordSrvConfig::render_embed_text(&template.content, replacements);
            if rendered.trim().is_empty() {
                None
            } else {
                Some(rendered)
            }
        };
        if template.embed_enabled {
            let embed = build_embed_json(template, replacements);
            let _ = self.bridge.send_embed(channel_id.to_owned(), content, embed);
        } else if let Some(text) = content {
            let _ = self.bridge.send_plain(channel_id.to_owned(), text);
        }
    }
}

fn register_event_handlers(load: &mut Load<DiscordSrv, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let cfg = plugin.config();
            let username = ev.name();
            let uuid = std_uuid_str(ev.player());
            let avatar = cfg.player_avatar_url(username, &uuid);
            let join_msg = extract_plain_text(ev.message());
            plugin.send_template_event(
                "join",
                &cfg.messages.join_message,
                &[
                    ("%username%", username),
                    ("%displayname%", username),
                    ("%usernamenoescapes%", username),
                    ("%displaynamenoescapes%", username),
                    ("%message%", &join_msg),
                    ("%embedavatarurl%", &avatar),
                ],
            );
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let cfg = plugin.config();
            let username = ev.name();
            let uuid = std_uuid_str(ev.player());
            let avatar = cfg.player_avatar_url(username, &uuid);
            let leave_msg = extract_plain_text(ev.message());
            plugin.send_template_event(
                "leave",
                &cfg.messages.leave_message,
                &[
                    ("%username%", username),
                    ("%displayname%", username),
                    ("%usernamenoescapes%", username),
                    ("%displaynamenoescapes%", username),
                    ("%message%", &leave_msg),
                    ("%embedavatarurl%", &avatar),
                ],
            );
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let cfg = plugin.config();
            let player = Player::new(ev.player());
            let username = player.name().unwrap_or_else(|_| "Player".to_owned());
            let uuid = std_uuid_str(ev.player());
            let avatar = cfg.player_avatar_url(&username, &uuid);
            let world = player_world_name(ev.player());
            let raw_msg = extract_plain_text(ev.message());
            let death_msg = if raw_msg.is_empty() {
                format!("{username} died")
            } else {
                raw_msg
            };
            plugin.send_template_event(
                "deaths",
                &cfg.messages.death_message,
                &[
                    ("%username%", &username),
                    ("%displayname%", &username),
                    ("%deathmessage%", &death_msg),
                    ("%world%", &world),
                    ("%embedavatarurl%", &avatar),
                ],
            );
            Ok(())
        })?;

    load.on::<event::PlayerAdvancementDone>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let adv_key = ev.advancement();
            // Skip internal recipe unlocks matching vanilla DiscordSRV behavior.
            if adv_key.contains(":recipes/") {
                return Ok(());
            }
            let cfg = plugin.config();
            let player = Player::new(ev.player());
            let username = player.name().unwrap_or_else(|_| "Player".to_owned());
            let uuid = std_uuid_str(ev.player());
            let avatar = cfg.player_avatar_url(&username, &uuid);
            let world = player_world_name(ev.player());
            let ann = extract_plain_text(ev.message());
            let title = if ann.is_empty() { adv_key } else { &ann };
            plugin.send_template_event(
                "awards",
                &cfg.messages.advancement_message,
                &[
                    ("%username%", &username),
                    ("%displayname%", &username),
                    ("%achievement%", title),
                    ("%world%", &world),
                    ("%embedavatarurl%", &avatar),
                ],
            );
            Ok(())
        })?;

    load.on::<event::PlayerChat>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            if ev.is_cancelled() {
                return Ok(());
            }
            let cfg = plugin.config();
            let Some(channel_id) = cfg.resolve_channel_id("global") else {
                return Ok(());
            };
            let username = ev.name();
            let world = player_world_name(ev.player());
            let formatted = cfg.format_mc_to_discord(username, username, None, &world, ev.text());
            let _ = plugin.bridge.send_plain(channel_id.to_owned(), formatted);
            Ok(())
        })?;

    Ok(())
}

impl ConcurrentPlugin for DiscordSrv {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/discordsrv"));
        let (cfg, warnings) = DiscordSrvConfig::load_from_data_dir(&data_dir);
        for w in &warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }

        let db_path = data_dir.join("discordsrv_links.db");
        let store = Arc::new(
            LinkStore::open(&db_path)
                .map_err(|e| Error::msg(format!("failed to open {}: {e}", db_path.display())))?,
        );

        // One-time read-only import of legacy accounts.aof if present next to config.yml.
        let aof_path = cfg.source_dir.join("accounts.aof");
        if aof_path.is_file() {
            match store.import_aof_file(&aof_path) {
                Ok(stats) if stats.imported > 0 => {
                    soulshale_plugin::info!(
                        "{PLUGIN_ID}: imported {} links from {} (skipped={}, ignored={})",
                        stats.imported,
                        aof_path.display(),
                        stats.skipped_existing,
                        stats.ignored_lines,
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    soulshale_plugin::warn!(
                        "{PLUGIN_ID}: failed reading {}: {e}",
                        aof_path.display()
                    );
                }
            }
        }

        let config_arc = Arc::new(RwLock::new(Arc::new(cfg)));
        let bridge = DiscordBridge::start(Arc::clone(&config_arc), Arc::clone(&store));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_event_handlers(load)?;

        Ok(Self {
            data_dir,
            config: config_arc,
            store,
            bridge,
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        let cfg = self.config();
        let links = self.store.link_count().unwrap_or(0);
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, state={}, token={}, channels={}, links={})",
            env!("CARGO_PKG_VERSION"),
            cfg.source_dir.display(),
            self.bridge.connection_state().label(),
            cfg.masked_token(),
            cfg.channels.len(),
            links,
        );
        if cfg.alert_server_lifecycle
            && !cfg.messages.server_startup_message.trim().is_empty()
            && let Some(ch) = cfg.resolve_channel_id("status")
        {
            if cfg.messages.server_lifecycle_as_embed {
                let embed = crate::discord::build_lifecycle_embed(
                    &cfg.messages.server_startup_message,
                    cfg.messages.server_startup_color,
                );
                let _ = self.bridge.send_embed(ch.to_owned(), None, embed);
            } else {
                let _ = self
                    .bridge
                    .send_plain(ch.to_owned(), cfg.messages.server_startup_message.clone());
            }
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let cfg = self.config();
        if cfg.alert_server_lifecycle
            && !cfg.messages.server_shutdown_message.trim().is_empty()
            && let Some(ch) = cfg.resolve_channel_id("status")
        {
            if cfg.messages.server_lifecycle_as_embed {
                let embed = crate::discord::build_lifecycle_embed(
                    &cfg.messages.server_shutdown_message,
                    cfg.messages.server_shutdown_color,
                );
                let _ = self.bridge.send_embed(ch.to_owned(), None, embed);
            } else {
                let _ = self
                    .bridge
                    .send_plain(ch.to_owned(), cfg.messages.server_shutdown_message.clone());
            }
        }
        self.bridge.stop();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent DiscordSrv);
