//! Pre-auth protection event handlers, join/leave lifecycle, and periodic timeout/reminder loop.

use std::sync::Arc;

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use soulshale_plugin::prelude::*;
use uuid::Uuid as StdUuid;

use crate::AuthGate;
use crate::locale::LocaleRegistry;
use crate::session::{TickAction, can_auto_relogin, is_command_allowed_pre_auth, normalize_ip, now_epoch_ms};

fn std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

fn abi_uuid(id: StdUuid) -> Uuid {
    uuid_from_bytes(*id.as_bytes())
}

/// Pure predicate checking whether a player movement delta represents an XYZ position change.
pub fn is_position_change(from: Location, to: Location) -> bool {
    let dx = from.pos.x - to.pos.x;
    let dy = from.pos.y - to.pos.y;
    let dz = from.pos.z - to.pos.z;
    (dx * dx + dy * dy + dz * dz) > 1e-6
}

/// Registers all login/join/leave handlers, pre-join Configuration dialog hook,
/// and pre-auth freeze guards at `Priority::LOWEST`.
pub fn register_handlers(load: &mut Load<AuthGate, soulshale_plugin::Concurrent>) -> Result<()> {
    // Pre-join graphical authentication dialogs during Configuration phase (Java 1.21.6+).
    load.on::<event::PlayerConfigure>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, ev| {
            crate::dialog::handle_player_configure(plugin, ev);
            Ok(())
        })?;

    // Native Bedrock Login/Register/Reset forms answered via `soulshale.bedrock`.
    load.on::<event::BedrockFormResponse>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, ev| {
            crate::bedrock::handle_form_response(plugin, ev);
            Ok(())
        })?;

    // Capture client IP on login before the player enters the world.
    load.on::<event::PlayerLogin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = std_uuid(ev.player());
            plugin.sessions().remember_login_ip(uuid, ev.address());
            Ok(())
        })?;

    // Evaluate auto-relogin or place player in the pre-auth frozen state on join.
    // Java 1.21.6+ players who passed the Configuration dialog are already marked authenticated.
    load.on::<event::PlayerJoin>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let raw_uuid = ev.player();
            let uuid = std_uuid(raw_uuid);
            let username = ev.name().to_owned();
            let player = Player::new(raw_uuid);
            let rt = plugin.runtime();

            // If pre-join Configuration dialog (or session bypass) already authenticated the player,
            // just deliver the welcome/restored message and skip in-game /login entirely!
            if plugin.sessions().is_authenticated(uuid) {
                let notice_key = plugin
                    .sessions()
                    .take_post_join_notice(uuid)
                    .unwrap_or("login.status.success");
                let _ = player.send(rt.locale.text(notice_key, &[]));
                return Ok(());
            }

            // Bedrock or legacy (< 1.21.6) clients cannot render Java 1.21.6+ pre-join dialogs:
            // fall back cleanly to session restoration or in-game /login / /register freeze guard.
            let ip = resolve_player_ip(plugin, uuid, player);
            let now_ms = now_epoch_ms();

            let account = match plugin.storage().get_by_uuid(uuid) {
                Ok(Some(acc)) => Some(acc),
                Ok(None) => plugin.storage().get_by_username(&username).ok().flatten(),
                Err(e) => {
                    soulshale_plugin::warn!("authgate: failed to load account for {username}: {e}");
                    None
                }
            };

            if let Some(ref acc) = account
                && can_auto_relogin(
                    acc,
                    &ip,
                    &rt.config,
                    plugin.sessions().plugin_boot_ms(),
                    now_ms,
                )
            {
                let token = acc.session_token.clone();
                if let Err(e) = plugin.storage().record_login(
                    uuid,
                    &username,
                    &ip,
                    now_ms,
                    token.as_deref(),
                ) {
                    soulshale_plugin::warn!("authgate: session refresh DB error for {username}: {e}");
                }
                plugin
                    .sessions()
                    .mark_authenticated(uuid, username, ip, token, now_ms);
                let _ = player.send(rt.locale.text("session.restored", &[]));
                return Ok(());
            }

            let (registered, requires_reset) = match account {
                Some(ref acc) if acc.requires_registration => (false, true),
                Some(_) => (true, false),
                None => (false, false),
            };

            // Enforce IP registration cap proactively if player is unregistered and kick-on-limit is true.
            if !registered
                && !requires_reset
                && rt.config.registration.max_accounts_per_ip > 0
                && let Ok(count) = plugin.storage().count_accounts_for_ip(&ip)
                && count >= rt.config.registration.max_accounts_per_ip
                && rt.config.registration.kick_on_limit
            {
                let _ = player.kick(rt.locale.text("register.error.ip-limit", &[]));
                return Ok(());
            }

            plugin.sessions().mark_unauthenticated(
                uuid,
                username.clone(),
                ip.clone(),
                registered,
                requires_reset,
                now_ms,
            );

            // Present native Bedrock Login/Register/Reset form if client joined via Bedrock frontend.
            if crate::bedrock::is_bedrock_player(raw_uuid) {
                let kind = if requires_reset {
                    crate::bedrock::BedrockFormKind::ResetNotice
                } else if registered {
                    crate::bedrock::BedrockFormKind::Login
                } else {
                    crate::bedrock::BedrockFormKind::Register
                };
                if let Err(e) = crate::bedrock::send_bedrock_auth_form(
                    plugin.sessions(),
                    &rt,
                    uuid,
                    &username,
                    &ip,
                    kind,
                    None,
                ) {
                    soulshale_plugin::warn!(
                        "authgate: failed to send native Bedrock auth form to {username}: {e}"
                    );
                }
            }

            send_auth_prompt(
                player,
                &rt.locale,
                &username,
                registered,
                requires_reset,
                rt.config.security.login_timeout_seconds,
            );
            Ok(())
        })?;

    // Clean up session state when player leaves.
    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            plugin.sessions().remove(std_uuid(ev.player()));
            Ok(())
        })?;

    // Clean up any dangling pre-join Configuration hold if a socket drops before finishing login.
    load.on::<event::PlayerConnectionClose>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, ev| {
            let uuid = std_uuid(ev.player());
            for pending in plugin.sessions().take_pending_configure_by_uuid(uuid) {
                let _ = soulshale_plugin::raw::network::release_configuration(pending.connection);
            }
            plugin.sessions().remove(uuid);
            Ok(())
        })?;

    // Freeze movement (allow looking around, block XYZ translation).
    load.on::<event::PlayerMove>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player()))
                && is_position_change(ev.from(), ev.to())
            {
                ev.cancel();
            }
            Ok(())
        })?;

    // Cancel block break & place.
    load.on::<event::BlockBreak>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    // Cancel world/entity interactions and attacks.
    load.on::<event::PlayerInteract>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerAttackEntity>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    // Cancel item drops, pickups, hand swap, consume.
    load.on::<event::PlayerDropItem>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::EntityPickupItem>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.entity())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerSwapHands>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerItemConsume>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    // Cancel inventory click, drag, and open.
    load.on::<event::InventoryClick>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::InventoryDrag>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::InventoryOpen>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    // Protect unauthenticated players from receiving or dealing damage and losing hunger.
    load.on::<event::EntityDamage>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let target_frozen = plugin.sessions().is_frozen(std_uuid(ev.entity()));
            let attacker_frozen = plugin.sessions().is_frozen(std_uuid(ev.attacker()));
            if target_frozen || attacker_frozen {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerFoodLevelChange>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            if plugin.sessions().is_frozen(std_uuid(ev.player())) {
                ev.cancel();
            }
            Ok(())
        })?;

    // Block chat while unauthenticated.
    load.on::<event::PlayerChat>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let uuid = std_uuid(ev.player());
            if plugin.sessions().is_frozen(uuid) {
                ev.cancel();
                let rt = plugin.runtime();
                let _ = Player::new(ev.player()).send(rt.locale.text("general.not-authenticated", &[]));
            }
            Ok(())
        })?;

    // Block non-auth commands while unauthenticated.
    load.on::<event::PlayerCommand>()
        .priority(Priority::LOWEST)
        .handle(|plugin, _ctx, ev| {
            let uuid = std_uuid(ev.player());
            if plugin.sessions().is_frozen(uuid) {
                let rt = plugin.runtime();
                if !is_command_allowed_pre_auth(ev.text(), &rt.config.security.allowed_commands) {
                    ev.cancel();
                    let _ = Player::new(ev.player())
                        .send(rt.locale.text("general.command-blocked", &[]));
                }
            }
            Ok(())
        })?;

    Ok(())
}

/// Starts the 1-second periodic task that sends reminders and kicks timed-out players.
pub fn start_watchdog(plugin: &AuthGate) -> Result<scheduler::TaskId> {
    let sessions = Arc::clone(plugin.sessions());
    let runtime_lock = plugin.runtime_handle();

    scheduler::every(Owner::Global, 20, 20, move |_ctx| {
        let rt = Arc::clone(&*runtime_lock.read());
        let now_ms = now_epoch_ms();
        let actions = sessions.collect_tick_actions(&rt.config, now_ms);
        for action in actions {
            match action {
                TickAction::TimeoutKick {
                    uuid,
                    timeout_seconds,
                } => {
                    sessions.remove(uuid);
                    let secs = timeout_seconds.to_string();
                    let _ = Player::new(abi_uuid(uuid))
                        .kick(rt.locale.text("login.status.timeout", &[("seconds", &secs)]));
                }
                TickAction::Remind {
                    uuid,
                    username,
                    registered,
                    requires_reset,
                    remaining_seconds,
                } => {
                    send_auth_reminder(
                        Player::new(abi_uuid(uuid)),
                        &rt.locale,
                        &username,
                        registered,
                        requires_reset,
                        remaining_seconds,
                    );
                }
            }
        }
        Ok(())
    })
}

fn resolve_player_ip(plugin: &AuthGate, uuid: StdUuid, player: Player) -> String {
    if let Some(ip) = plugin.sessions().take_login_ip(uuid)
        && !ip.is_empty()
        && ip != "unknown"
    {
        return ip;
    }
    let mut from_client = None;
    let _ = player.client(|info| {
        // SAFETY: `info.address` is lent by the host for the duration of this closure.
        if let Some(addr) = unsafe { info.address.to_str() } {
            let norm = normalize_ip(addr);
            if norm != "unknown" {
                from_client = Some(norm);
            }
        }
    });
    from_client.unwrap_or_else(|| "unknown".to_owned())
}

/// Sends initial join title, subtitle, actionbar, and chat body prompt.
pub fn send_auth_prompt(
    player: Player,
    locale: &LocaleRegistry,
    username: &str,
    registered: bool,
    requires_reset: bool,
    timeout_seconds: u64,
) {
    let (title_key, subtitle_key, body_key) = if requires_reset {
        (
            "reset.dialog.title",
            "register.dialog.subtitle",
            "reset.dialog.body",
        )
    } else if registered {
        (
            "login.dialog.title",
            "login.dialog.subtitle",
            "login.dialog.body",
        )
    } else {
        (
            "register.dialog.title",
            "register.dialog.subtitle",
            "register.dialog.body",
        )
    };

    let title = locale.text(title_key, &[("player", username)]);
    let subtitle = locale.text(subtitle_key, &[("player", username)]);
    let body = locale.text(body_key, &[("player", username)]);
    let _ = player.title(&title, &subtitle, 10, 100, 20);
    let _ = player.send(body);

    let secs = timeout_seconds.to_string();
    let bar_key = if registered && !requires_reset {
        "login.reminder.actionbar"
    } else {
        "register.reminder.actionbar"
    };
    let _ = player.action_bar(locale.text(bar_key, &[("seconds", &secs)]));
}

fn send_auth_reminder(
    player: Player,
    locale: &LocaleRegistry,
    username: &str,
    registered: bool,
    requires_reset: bool,
    remaining_seconds: u64,
) {
    let secs = remaining_seconds.to_string();
    let (title_key, subtitle_key, bar_key, chat_key) = if registered && !requires_reset {
        (
            "login.dialog.title",
            "login.dialog.subtitle",
            "login.reminder.actionbar",
            "login.reminder.chat",
        )
    } else if requires_reset {
        (
            "reset.dialog.title",
            "register.dialog.subtitle",
            "register.reminder.actionbar",
            "register.reminder.chat",
        )
    } else {
        (
            "register.dialog.title",
            "register.dialog.subtitle",
            "register.reminder.actionbar",
            "register.reminder.chat",
        )
    };

    let title = locale.text(title_key, &[("player", username)]);
    let subtitle = locale.text(subtitle_key, &[("player", username)]);
    let _ = player.title(&title, &subtitle, 0, 80, 10);
    let _ = player.action_bar(locale.text(bar_key, &[("seconds", &secs)]));
    let _ = player.send(locale.text(chat_key, &[("seconds", &secs)]));
}
