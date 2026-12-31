//! Commands and permissions for `discordsrv`:
//! - `/dsrv` & `/discordsrv`: `status`, `reload`, `link`, `unlink`, `linked`, `broadcast`, `debug`
//! - `/discord`: `link`, `unlink`, `info`
//! - `/link` & `/unlink` convenience aliases

use abi_support::ffi::uuid_to_bytes;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};
use uuid::Uuid as StdUuid;

use crate::DiscordSrv;

/// Basic player permission for `/discord`, `/link`, `/unlink`.
pub const PERM_USE: &str = "discordsrv.use";
/// Permission to generate account linking codes.
pub const PERM_LINK: &str = "discordsrv.link";
/// Permission to unlink own Discord account.
pub const PERM_UNLINK: &str = "discordsrv.unlink";
/// Permission to inspect linked accounts.
pub const PERM_LINKED: &str = "discordsrv.linked";
/// Permission to broadcast messages to Discord.
pub const PERM_BROADCAST: &str = "discordsrv.broadcast";
/// Permission to view status / reload / debug DiscordSRV.
pub const PERM_ADMIN: &str = "discordsrv.admin";

/// All permission nodes registered by `discordsrv`.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 6] = [
    (PERM_USE, PermissionDefault::True),
    (PERM_LINK, PermissionDefault::True),
    (PERM_UNLINK, PermissionDefault::True),
    (PERM_LINKED, PermissionDefault::Op),
    (PERM_BROADCAST, PermissionDefault::Op),
    (PERM_ADMIN, PermissionDefault::Op),
];

fn std_uuid_str(raw: Uuid) -> String {
    StdUuid::from_bytes(uuid_to_bytes(raw))
        .hyphenated()
        .to_string()
}

/// Registers all permission nodes with the Soulshale host.
pub fn register_permissions(load: &mut Load<DiscordSrv, soulshale_plugin::Concurrent>) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers bilingual (VI + EN) permission metadata with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(
        PERM_USE,
        "Xem thông tin và liên kết mời Discord",
        "View Discord info and invite link",
        "/discord",
        1,
    );
    reg(
        PERM_LINK,
        "Tạo mã liên kết tài khoản Discord",
        "Generate a Discord account linking code",
        "/link",
        1,
    );
    reg(
        PERM_UNLINK,
        "Hủy liên kết tài khoản Discord của bản thân",
        "Unlink your own Discord account",
        "/unlink",
        1,
    );
    reg(
        PERM_LINKED,
        "Kiểm tra trạng thái liên kết tài khoản người chơi",
        "Check account link status for players",
        "/dsrv linked",
        2,
    );
    reg(
        PERM_BROADCAST,
        "Gửi thông báo trực tiếp tới kênh Discord",
        "Broadcast a message directly to Discord",
        "/dsrv broadcast",
        2,
    );
    reg(
        PERM_ADMIN,
        "Quản trị trạng thái, reload và debug DiscordSRV",
        "Manage DiscordSRV status, reload and debug",
        "/dsrv",
        2,
    );
}

/// Registers `/dsrv`, `/discordsrv`, `/discord`, `/link`, and `/unlink` command trees.
pub fn register_commands(load: &mut Load<DiscordSrv, soulshale_plugin::Concurrent>) -> Result<()> {
    type Cmd = Command<DiscordSrv, soulshale_plugin::Concurrent>;

    for root in ["dsrv", "discordsrv"] {
        load.command(
            Cmd::literal(root)
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_status(plugin, inv))
                .then(
                    Cmd::literal("status")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_status(plugin, inv)),
                )
                .then(
                    Cmd::literal("info")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_status(plugin, inv)),
                )
                .then(
                    Cmd::literal("reload")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_reload(plugin, inv)),
                )
                .then(
                    Cmd::literal("link")
                        .requires(PERM_LINK)
                        .executes(|plugin, _ctx, inv| handle_link(plugin, inv)),
                )
                .then(
                    Cmd::literal("unlink")
                        .requires(PERM_UNLINK)
                        .executes(|plugin, _ctx, inv| handle_unlink(plugin, inv)),
                )
                .then(
                    Cmd::literal("linked")
                        .requires(PERM_LINKED)
                        .executes(|plugin, _ctx, inv| handle_linked(plugin, inv, None))
                        .then(Cmd::argument("target", ArgType::Word).executes(
                            |plugin, _ctx, inv| {
                                let target = inv.string("target").map(str::to_owned);
                                handle_linked(plugin, inv, target)
                            },
                        )),
                )
                .then(
                    Cmd::literal("broadcast")
                        .requires(PERM_BROADCAST)
                        .then(Cmd::argument("message", ArgType::GreedyString).executes(
                            |plugin, _ctx, inv| {
                                let msg = inv.string("message").unwrap_or_default();
                                handle_broadcast(plugin, inv, msg)
                            },
                        )),
                )
                .then(
                    Cmd::literal("debug")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_debug(plugin, inv)),
                ),
        )?;
    }

    load.command(
        Cmd::literal("discord")
            .requires(PERM_USE)
            .executes(|plugin, _ctx, inv| handle_info(plugin, inv))
            .then(
                Cmd::literal("info")
                    .requires(PERM_USE)
                    .executes(|plugin, _ctx, inv| handle_info(plugin, inv)),
            )
            .then(
                Cmd::literal("link")
                    .requires(PERM_LINK)
                    .executes(|plugin, _ctx, inv| handle_link(plugin, inv)),
            )
            .then(
                Cmd::literal("unlink")
                    .requires(PERM_UNLINK)
                    .executes(|plugin, _ctx, inv| handle_unlink(plugin, inv)),
            ),
    )?;

    load.command(
        Cmd::literal("link")
            .requires(PERM_LINK)
            .executes(|plugin, _ctx, inv| handle_link(plugin, inv)),
    )?;

    load.command(
        Cmd::literal("unlink")
            .requires(PERM_UNLINK)
            .executes(|plugin, _ctx, inv| handle_unlink(plugin, inv)),
    )?;

    Ok(())
}

fn handle_status(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let state = plugin.bridge().connection_state();
    let bot_name = plugin
        .bridge()
        .bot_username()
        .unwrap_or_else(|| "none".to_owned());
    let links = plugin.store().link_count().unwrap_or(0);
    let console_ch = cfg.console_channel_id.as_deref().unwrap_or("disabled");

    inv.reply(&Text::plain(format!(
        "DiscordSRV v{} | state={} | bot={} | token={} | channels={} | console={} | links={} | alerts={}",
        env!("CARGO_PKG_VERSION"),
        state.label(),
        bot_name,
        cfg.masked_token(),
        cfg.channels.len(),
        console_ch,
        links,
        cfg.alerts.len(),
    )))?;
    Ok(1)
}

fn handle_reload(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let (cfg, warnings) = plugin.reload_config();
    inv.reply(&Text::plain(format!(
        "DiscordSRV reloaded (dir={}, channels={}, alerts={}, token={}, warnings={})",
        cfg.source_dir.display(),
        cfg.channels.len(),
        cfg.alerts.len(),
        cfg.masked_token(),
        warnings.len(),
    )))?;
    Ok(1)
}

fn handle_info(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let invite = if cfg.invite_link.trim().is_empty() {
        "not configured"
    } else {
        cfg.invite_link.trim()
    };
    let text = cfg.messages.discord_command_format.replace("{INVITE}", invite);
    inv.reply(&Text::plain(text))?;
    Ok(1)
}

fn handle_link(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let Sender::Player(player_uuid) = inv.sender() else {
        inv.reply(&Text::plain("Only players can generate an account linking code."))?;
        return Ok(0);
    };
    let player = Player::new(player_uuid);
    let uuid = std_uuid_str(player_uuid);
    let name = player.name().unwrap_or_else(|_| "Player".to_owned());

    if let Ok(Some(existing)) = plugin.store().find_by_mc(&uuid) {
        inv.reply(&Text::plain(format!(
            "Your account is already linked to Discord ID {}. Use /unlink first.",
            existing.discord_id
        )))?;
        return Ok(0);
    }

    let linking = plugin.config().linking.clone();
    let ttl = linking.code_ttl_seconds;
    match plugin.store().create_pending_code_with_format(
        &uuid,
        &name,
        ttl,
        linking.code_length,
        linking.digits_only,
    ) {
        Ok(pending) => {
            inv.reply(&Text::plain(format!(
                "DM the Discord bot with code `{}` (expires in {}s) to link your account.",
                pending.code, ttl
            )))?;
            Ok(1)
        }
        Err(e) => {
            inv.reply(&Text::plain(format!("Failed to create linking code: {e}")))?;
            Ok(0)
        }
    }
}

fn handle_unlink(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let Sender::Player(player_uuid) = inv.sender() else {
        inv.reply(&Text::plain("Only players can unlink their own account."))?;
        return Ok(0);
    };
    let uuid = std_uuid_str(player_uuid);
    match plugin.store().unlink_by_mc(&uuid) {
        Ok(true) => {
            inv.reply(&Text::plain("Your Discord account has been unlinked."))?;
            Ok(1)
        }
        Ok(false) => {
            inv.reply(&Text::plain("Your account is not currently linked to Discord."))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&Text::plain(format!("Failed to unlink account: {e}")))?;
            Ok(0)
        }
    }
}

fn handle_linked(
    plugin: &DiscordSrv,
    inv: &Invocation<'_>,
    target: Option<String>,
) -> Result<i32> {
    let Some(query) = target.filter(|s| !s.trim().is_empty()) else {
        let total = plugin.store().link_count().unwrap_or(0);
        inv.reply(&Text::plain(format!(
            "Total linked accounts: {total}. Usage: /dsrv linked <discord_id|uuid>"
        )))?;
        return Ok(1);
    };
    let trimmed = query.trim();
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        match plugin.store().find_by_discord(trimmed) {
            Ok(Some(rec)) => {
                inv.reply(&Text::plain(format!(
                    "Discord {} <-> MC {} (source={})",
                    rec.discord_id, rec.mc_uuid, rec.source
                )))?;
                return Ok(1);
            }
            Ok(None) => {
                inv.reply(&Text::plain(format!(
                    "No Minecraft account linked to Discord ID {trimmed}."
                )))?;
                return Ok(0);
            }
            Err(e) => {
                inv.reply(&Text::plain(format!("Database lookup failed: {e}")))?;
                return Ok(0);
            }
        }
    }

    match plugin.store().find_by_mc(trimmed) {
        Ok(Some(rec)) => {
            inv.reply(&Text::plain(format!(
                "MC {} <-> Discord {} (source={})",
                rec.mc_uuid, rec.discord_id, rec.source
            )))?;
            Ok(1)
        }
        Ok(None) => {
            inv.reply(&Text::plain(format!(
                "No Discord account linked to MC UUID {trimmed}."
            )))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&Text::plain(format!("Database lookup failed: {e}")))?;
            Ok(0)
        }
    }
}

fn handle_broadcast(plugin: &DiscordSrv, inv: &Invocation<'_>, msg: &str) -> Result<i32> {
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        inv.reply(&Text::plain("Usage: /dsrv broadcast <message>"))?;
        return Ok(0);
    }
    let cfg = plugin.config();
    let Some(channel_id) = cfg
        .resolve_channel_id("broadcasts")
        .or_else(|| cfg.resolve_channel_id("global"))
    else {
        inv.reply(&Text::plain("No Discord channel is configured for broadcasts."))?;
        return Ok(0);
    };
    if plugin.bridge().send_plain(channel_id.to_owned(), trimmed) {
        inv.reply(&Text::plain(format!("Broadcast queued to channel {channel_id}.")))?;
        Ok(1)
    } else {
        inv.reply(&Text::plain(
            "DiscordSRV is offline (no active bot token). Message was not sent.",
        ))?;
        Ok(0)
    }
}

fn handle_debug(plugin: &DiscordSrv, inv: &Invocation<'_>) -> Result<i32> {
    let cfg = plugin.config();
    let channels_summary = if cfg.channels.is_empty() {
        "none".to_owned()
    } else {
        cfg.channels
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    inv.reply(&Text::plain(format!(
        "DiscordSRV debug | source_dir={} | live_token={} | token={} | channels=[{}] | console={:?} | list_cmd={} ({}) | chat_console_cmd={} ({})",
        cfg.source_dir.display(),
        cfg.has_live_token(),
        cfg.masked_token(),
        channels_summary,
        cfg.console_channel_id,
        cfg.list_command_enabled,
        cfg.list_command_message,
        cfg.chat_console_command_enabled,
        cfg.chat_console_command_prefix,
    )))?;
    Ok(1)
}
