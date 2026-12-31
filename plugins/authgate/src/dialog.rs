//! 1:1 native Rust pre-join Configuration-phase Dialog flow matching `SparkLogin 2.0.0`.
//!
//! Uses Soulshale's `PLAYER_CONFIGURE`, `hold_configuration`/`release_configuration`,
//! `network::encode("minecraft:show_dialog")`, `network::encode("minecraft:disconnect")`,
//! `raw::network::send_connection`, and a serverbound Configuration packet listener for
//! `minecraft:custom_click_action` (since Soulshale does not currently emit
//! `PLAYER_CUSTOM_CLICK` during the Configuration state).

use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::Mutex;
use soulshale_plugin::abi::network::{packet_id as abi_packet_id, packet_state};
use soulshale_plugin::nbt::{Compound, Nbt};
use soulshale_plugin::network;
use soulshale_plugin::prelude::*;
use soulshale_plugin::raw;
use soulshale_plugin::scheduler::TaskId;
use std::sync::atomic::{AtomicUsize, Ordering};
use uuid::Uuid as StdUuid;

use crate::AuthGate;
use crate::config::SparkLoginConfig;
use crate::crypto::{hash_password, needs_rehash, verify_password};
use crate::locale::LocaleRegistry;
use crate::session::{can_auto_relogin, normalize_ip, now_epoch_ms};
use crate::storage::AuthStorage;

/// Minimum Java protocol version supporting native dialogs (Minecraft 1.21.6).
pub const DIALOG_MIN_PROTOCOL: i32 = 771;

/// Exact SparkLogin custom click action identifiers (`DialogFactory`).
pub const ACTION_LOGIN_SUBMIT: &str = "sparklogin:login_submit";
/// Cancel button on the Login dialog.
pub const ACTION_LOGIN_CANCEL: &str = "sparklogin:login_cancel";
/// Submit button on the Register dialog.
pub const ACTION_REGISTER_SUBMIT: &str = "sparklogin:register_submit";
/// Cancel button on the Register dialog.
pub const ACTION_REGISTER_CANCEL: &str = "sparklogin:register_cancel";
/// Continue button on the Account Reset Detected notice dialog.
pub const ACTION_RESET_CONTINUE: &str = "sparklogin:reset_continue";

/// Active dialog screen currently displayed to a configuring player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingDialogScreen {
    /// Returning player password verification dialog.
    Login,
    /// New player account creation (or post-reset password creation) dialog.
    Register,
    /// One-button administrator reset warning notice dialog.
    ResetNotice,
}

/// Pending Configuration-phase authentication record keyed by `connection` id.
#[derive(Clone, Debug)]
pub struct PendingConfigure {
    /// Network connection id (`soulshale.network`).
    pub connection: u64,
    /// Player UUID.
    pub uuid: StdUuid,
    /// Player username.
    pub username: String,
    /// Normalized IP address.
    pub ip: String,
    /// Client protocol version.
    pub protocol: i32,
    /// Currently shown screen.
    pub screen: PendingDialogScreen,
    /// Failed login attempt counter for this connection attempt.
    pub attempts: u32,
    /// Timestamp (ms) when configuration hold began.
    pub started_at_ms: i64,
    /// Timestamp (ms) of the last failed password submission.
    pub last_attempt_ms: i64,
    /// Whether an inline password verification or brute-force retry task is already scheduled.
    pub busy: bool,
}

/// Converts a [`Text`] into an NBT tag compatible with Minecraft 1.21.6+ text codecs.
pub fn text_to_nbt(text: &Text) -> Nbt {
    if text.is_json() {
        Nbt::from_json(text.as_str()).unwrap_or_else(|_| Nbt::String(text.as_str().to_owned()))
    } else {
        Nbt::String(text.as_str().to_owned())
    }
}

/// Builds a `minecraft:plain_message` dialog body element, optionally appending an inline status notice.
fn build_body_list(body: &Text, status: Option<&Text>) -> Nbt {
    let mut elements = vec![Nbt::Compound(
        Compound::new()
            .with("type", "minecraft:plain_message")
            .with("contents", text_to_nbt(body)),
    )];
    if let Some(msg) = status {
        elements.push(Nbt::Compound(
            Compound::new()
                .with("type", "minecraft:plain_message")
                .with("contents", text_to_nbt(msg)),
        ));
    }
    Nbt::List(elements)
}

/// Builds a `minecraft:text` dialog input control.
fn build_text_input(key: &str, label: &Text, max_length: i32) -> Nbt {
    Nbt::Compound(
        Compound::new()
            .with("type", "minecraft:text")
            .with("key", key)
            .with("label", text_to_nbt(label))
            .with("max_length", max_length.max(1)),
    )
}

/// Builds a button entry for `minecraft:multi_action` or `minecraft:notice` using
/// `minecraft:dynamic/custom` so the client submits all input values as a compound NBT payload.
fn build_action_button(label: &Text, action_id: &str) -> Nbt {
    Nbt::Compound(
        Compound::new()
            .with("label", text_to_nbt(label))
            .with(
                "action",
                Compound::new()
                    .with("type", "minecraft:dynamic/custom")
                    .with("id", action_id),
            ),
    )
}

/// Builds the 1:1 SparkLogin Login dialog compound (`minecraft:multi_action`).
pub fn build_login_dialog(
    locale: &LocaleRegistry,
    username: &str,
    _config: &SparkLoginConfig,
    status_message: Option<&Text>,
) -> Compound {
    let title = locale.text("login.dialog.title", &[("player", username)]);
    let body = locale.text("login.dialog.body", &[("player", username)]);
    let password_label = locale.text("login.dialog.password-label", &[("player", username)]);
    let submit_label = locale.text("login.dialog.submit-button", &[("player", username)]);
    let cancel_label = locale.text("login.dialog.cancel-button", &[("player", username)]);
    let max_len = 64i32;

    let dialog = Compound::new()
        .with("type", "minecraft:multi_action")
        .with("title", text_to_nbt(&title))
        .with("body", build_body_list(&body, status_message))
        .with(
            "inputs",
            Nbt::List(vec![build_text_input("password", &password_label, max_len)]),
        )
        .with("can_close_with_escape", false)
        .with("pause", false)
        .with("after_action", "wait_for_response")
        .with("columns", 2i32)
        .with(
            "actions",
            Nbt::List(vec![
                build_action_button(&submit_label, ACTION_LOGIN_SUBMIT),
                build_action_button(&cancel_label, ACTION_LOGIN_CANCEL),
            ]),
        );
    Compound::new().with("dialog", dialog)
}

/// Builds the 1:1 SparkLogin Register dialog compound (`minecraft:multi_action`).
pub fn build_register_dialog(
    locale: &LocaleRegistry,
    username: &str,
    config: &SparkLoginConfig,
    status_message: Option<&Text>,
) -> Compound {
    let min_s = config.registration.min_password_length.to_string();
    let max_s = config.registration.max_password_length.to_string();
    let vars = [("player", username), ("min", &min_s), ("max", &max_s)];

    let title = locale.text("register.dialog.title", &vars);
    let body = locale.text("register.dialog.body", &vars);
    let password_label = locale.text("register.dialog.password-label", &vars);
    let confirm_label = locale.text("register.dialog.confirm-label", &vars);
    let submit_label = locale.text("register.dialog.submit-button", &vars);
    let cancel_label = locale.text("register.dialog.cancel-button", &vars);
    let max_len = i32::try_from(config.registration.max_password_length).unwrap_or(64);

    let mut inputs = vec![build_text_input("password", &password_label, max_len)];
    if config.registration.require_confirmation_field {
        inputs.push(build_text_input("confirm_password", &confirm_label, max_len));
    }

    let dialog = Compound::new()
        .with("type", "minecraft:multi_action")
        .with("title", text_to_nbt(&title))
        .with("body", build_body_list(&body, status_message))
        .with("inputs", Nbt::List(inputs))
        .with("can_close_with_escape", false)
        .with("pause", false)
        .with("after_action", "wait_for_response")
        .with("columns", 2i32)
        .with(
            "actions",
            Nbt::List(vec![
                build_action_button(&submit_label, ACTION_REGISTER_SUBMIT),
                build_action_button(&cancel_label, ACTION_REGISTER_CANCEL),
            ]),
        );
    Compound::new().with("dialog", dialog)
}

/// Builds the 1:1 SparkLogin Account Reset Detected dialog compound (`minecraft:notice`).
pub fn build_reset_dialog(locale: &LocaleRegistry, username: &str) -> Compound {
    let vars = [("player", username)];
    let title = locale.text("reset.dialog.title", &vars);
    let body = locale.text("reset.dialog.body", &vars);
    let continue_label = locale.text("reset.dialog.continue-button", &vars);

    let dialog = Compound::new()
        .with("type", "minecraft:notice")
        .with("title", text_to_nbt(&title))
        .with("body", build_body_list(&body, None))
        .with("can_close_with_escape", false)
        .with("pause", false)
        .with("after_action", "wait_for_response")
        .with(
            "action",
            build_action_button(&continue_label, ACTION_RESET_CONTINUE),
        );
    Compound::new().with("dialog", dialog)
}

/// Decoded fields of a serverbound Configuration `minecraft:custom_click_action` packet.
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedCustomClick {
    /// Namespaced identifier (e.g. `sparklogin:login_submit`).
    pub id: String,
    /// Optional decoded compound payload from dialog inputs.
    pub payload: Option<Compound>,
}

/// Reads a Minecraft VarInt from `buf` returning `(value, remaining)`.
fn read_varint(buf: &[u8]) -> Option<(i32, &[u8])> {
    let mut num = 0u32;
    let mut shift = 0u32;
    for (i, &b) in buf.iter().enumerate() {
        let low = u32::from(b & 0x7f);
        num |= low << shift;
        if b & 0x80 == 0 {
            return Some((num.cast_signed(), &buf[i + 1..]));
        }
        shift += 7;
        if shift >= 35 {
            return None;
        }
    }
    None
}

/// Parses raw serverbound `minecraft:custom_click_action` packet body (`id` VarInt + Identifier +
/// length-prefixed network NBT payload) without requiring a host round-trip.
pub fn parse_custom_click_packet(body: &[u8]) -> Option<DecodedCustomClick> {
    let (_pkt_id, rest) = read_varint(body)?;
    let (id_len, rest) = read_varint(rest)?;
    let id_len = usize::try_from(id_len).ok()?;
    let (id_bytes, rest) = rest.split_at_checked(id_len)?;
    let id = std::str::from_utf8(id_bytes).ok()?.to_owned();

    let (payload_len, rest) = read_varint(rest)?;
    let payload_len = usize::try_from(payload_len).ok()?;
    let payload_bytes = rest.get(..payload_len)?;
    let payload = if payload_bytes.is_empty() || payload_bytes == [0] {
        None
    } else {
        decode_network_nbt_compound(payload_bytes)
    };
    Some(DecodedCustomClick { id, payload })
}

/// Decodes a nameless network NBT compound (type byte `10`, no root name, followed by entries).
///
/// Reuses `soulshale_plugin::nbt::Compound::from_bytes` by inserting the empty root name `[0, 0]`
/// expected by file/ABI NBT encoding.
pub fn decode_network_nbt_compound(network_bytes: &[u8]) -> Option<Compound> {
    let (&tag_type, tail) = network_bytes.split_first()?;
    if tag_type != 10 {
        return None;
    }
    let mut named = Vec::with_capacity(network_bytes.len() + 2);
    named.push(10);
    named.push(0);
    named.push(0);
    named.extend_from_slice(tail);
    Compound::from_bytes(&named).ok()
}

/// Extracts a string input value by key from a decoded custom click payload compound.
pub fn payload_text<'a>(payload: Option<&'a Compound>, key: &str) -> Option<&'a str> {
    payload?.get(key)?.as_str()
}

/// Sends a Configuration-phase `minecraft:show_dialog` packet to `connection`.
pub fn send_config_dialog(connection: u64, dialog_packet_value: &Compound) -> Result<()> {
    let body = network::encode(
        packet_state::CONFIGURATION,
        true,
        "minecraft:show_dialog",
        dialog_packet_value,
    )?;
    raw::network::send_connection(connection, &body, 0)
}

/// Sends a Configuration-phase `minecraft:disconnect` packet with a styled reason.
pub fn send_config_disconnect(connection: u64, reason: &Text) -> Result<()> {
    let value = Compound::new().with("reason", text_to_nbt(reason));
    let body = network::encode(
        packet_state::CONFIGURATION,
        true,
        "minecraft:disconnect",
        &value,
    )?;
    raw::network::send_connection(connection, &body, 0)
}

/// Handles `PLAYER_CONFIGURE` for Java clients supporting dialogs (`protocol >= 771`).
pub fn handle_player_configure(plugin: &AuthGate, ev: &event::PlayerConfigureEvent<'_>) {
    let protocol = ev.protocol();
    if protocol < DIALOG_MIN_PROTOCOL {
        return;
    }

    let connection = ev.connection();
    let uuid = StdUuid::from_bytes(uuid_to_bytes(ev.player()));
    let username = ev.name().to_owned();
    let ip = normalize_ip(ev.address());
    let rt = plugin.runtime();
    let now_ms = now_epoch_ms();

    let account = match plugin.storage().get_by_uuid(uuid) {
        Ok(Some(acc)) => Some(acc),
        Ok(None) => plugin.storage().get_by_username(&username).ok().flatten(),
        Err(e) => {
            soulshale_plugin::error!("authgate: DB error while configuring {username}: {e}");
            let _ = send_config_disconnect(
                connection,
                &rt.locale.text("dialog.error.db-connect", &[]),
            );
            return;
        }
    };

    // Session bypass (1:1 SparkLogin ConnectionConfigureListener behavior).
    if let Some(ref acc) = account
        && can_auto_relogin(
            acc,
            &ip,
            &rt.config,
            plugin.sessions().plugin_boot_ms(),
            now_ms,
        )
    {
        let token = acc
            .session_token
            .clone()
            .or_else(|| rt.config.session.enabled.then(|| StdUuid::new_v4().hyphenated().to_string()));
        let target_uuid = StdUuid::parse_str(&acc.uuid).unwrap_or(uuid);
        if let Err(e) =
            plugin
                .storage()
                .record_login(target_uuid, &username, &ip, now_ms, token.as_deref())
        {
            soulshale_plugin::warn!("authgate: session refresh DB error for {username}: {e}");
        }
        plugin
            .sessions()
            .mark_authenticated(uuid, username, ip, token, now_ms);
        plugin.sessions().queue_post_join_notice(uuid, "session.restored");
        return;
    }

    // Decide initial screen and enforce IP account limit before showing Register dialog.
    let (screen, ip_warning) = match account {
        Some(ref acc) if acc.requires_registration => (PendingDialogScreen::ResetNotice, false),
        Some(_) => (PendingDialogScreen::Login, false),
        None => {
            let max_per_ip = rt.config.registration.max_accounts_per_ip;
            let mut warn = false;
            if max_per_ip > 0 && ip != "unknown" {
                match plugin.storage().count_accounts_for_ip(&ip) {
                    Ok(count) if count >= max_per_ip => {
                        if rt.config.registration.kick_on_limit {
                            let msg = rt.locale.text("register.error.ip-limit", &[]);
                            let _ = send_config_disconnect(connection, &msg);
                            return;
                        }
                        warn = true;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        soulshale_plugin::warn!(
                            "authgate: failed IP limit check for {username}: {e}"
                        );
                    }
                }
            }
            (PendingDialogScreen::Register, warn)
        }
    };

    // Reject excess concurrent configuring sessions cleanly BEFORE holding configuration.
    if plugin.sessions().pending_configure_len() >= MAX_PENDING_CONFIGURE {
        let _ = send_config_disconnect(
            connection,
            &rt.locale.text("dialog.error.too-many-pending", &[]),
        );
        return;
    }

    // Hold configuration BEFORE sending show_dialog so the server never finishes configuration early.
    if let Err(e) = raw::network::hold_configuration(connection) {
        soulshale_plugin::warn!("authgate: hold_configuration failed for {username}: {e}");
        return;
    }

    plugin.sessions().insert_pending_configure(PendingConfigure {
        connection,
        uuid,
        username: username.clone(),
        ip,
        protocol,
        screen,
        attempts: 0,
        started_at_ms: now_ms,
        last_attempt_ms: 0,
        busy: false,
    });

    let status_note = ip_warning.then(|| rt.locale.text("register.error.ip-limit", &[]));
    let packet_val = match screen {
        PendingDialogScreen::Login => {
            build_login_dialog(&rt.locale, &username, &rt.config, status_note.as_ref())
        }
        PendingDialogScreen::Register => {
            build_register_dialog(&rt.locale, &username, &rt.config, status_note.as_ref())
        }
        PendingDialogScreen::ResetNotice => build_reset_dialog(&rt.locale, &username),
    };

    if let Err(e) = send_config_dialog(connection, &packet_val) {
        soulshale_plugin::error!("authgate: failed to send pre-join dialog to {username}: {e}");
        plugin.sessions().remove_pending_configure(connection);
        let _ = raw::network::release_configuration(connection);
    }
}

/// Registers the serverbound Configuration `minecraft:custom_click_action` packet listener.
pub fn register_packet_listener(plugin: &AuthGate) -> Result<u64> {
    let custom_click_id = network::packet_id(
        packet_state::CONFIGURATION,
        false,
        "minecraft:custom_click_action",
    )
    .unwrap_or(abi_packet_id::ANY);

    let runtime_lock = plugin.runtime_handle();
    let storage = Arc::clone(plugin.storage());
    let sessions = Arc::clone(plugin.sessions());

    network::listen(false, packet_state::CONFIGURATION, custom_click_id).handle(move |pkt| {
        let Some(click) = parse_custom_click_packet(pkt.body()) else {
            return Ok(());
        };
        if !click.id.starts_with("sparklogin:") {
            return Ok(());
        }
        let connection = pkt.connection();
        let Some(pending) = sessions.get_pending_configure(connection) else {
            return Ok(());
        };
        // Consume packet so core never logs/ignores it unexpectedly.
        pkt.cancel();

        let rt = Arc::clone(&*runtime_lock.read());
        match click.id.as_str() {
            ACTION_LOGIN_CANCEL | ACTION_REGISTER_CANCEL => {
                sessions.remove_pending_configure(connection);
                let msg = rt.locale.text("general.canceled", &[]);
                let _ = send_config_disconnect(connection, &msg);
                let _ = raw::network::release_configuration(connection);
            }
            ACTION_RESET_CONTINUE => {
                sessions.set_pending_screen(connection, PendingDialogScreen::Register);
                let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, None);
                if let Err(e) = send_config_dialog(connection, &dlg) {
                    soulshale_plugin::warn!(
                        "authgate: failed to show register dialog after reset for {}: {e}",
                        pending.username
                    );
                }
            }
            ACTION_LOGIN_SUBMIT => {
                if !sessions.try_mark_pending_busy(connection) {
                    return Ok(());
                }
                let Some(_permit_check) = AuthWorkerPermit::try_acquire() else {
                    sessions.clear_pending_busy(connection);
                    let note = rt.locale.text("dialog.error.server-busy", &[]);
                    let dlg = build_login_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
                    let _ = send_config_dialog(connection, &dlg);
                    return Ok(());
                };
                let password = payload_text(click.payload.as_ref(), "password")
                    .unwrap_or("")
                    .to_owned();
                let storage_clone = Arc::clone(&storage);
                let sessions_clone = Arc::clone(&sessions);
                let rt_clone = Arc::clone(&rt);
                let spawned = std::thread::Builder::new()
                    .name("authgate-dialog-login".to_owned())
                    .spawn(move || {
                        process_login_submit(
                            &storage_clone,
                            &sessions_clone,
                            &rt_clone,
                            &pending,
                            &password,
                            _permit_check,
                        );
                    });
                if spawned.is_err() {
                    sessions.clear_pending_busy(connection);
                }
            }
            ACTION_REGISTER_SUBMIT => {
                if !sessions.try_mark_pending_busy(connection) {
                    return Ok(());
                }
                let Some(_permit_check) = AuthWorkerPermit::try_acquire() else {
                    sessions.clear_pending_busy(connection);
                    let note = rt.locale.text("dialog.error.server-busy", &[]);
                    let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
                    let _ = send_config_dialog(connection, &dlg);
                    return Ok(());
                };
                let password = payload_text(click.payload.as_ref(), "password")
                    .unwrap_or("")
                    .to_owned();
                let confirm = payload_text(click.payload.as_ref(), "confirm_password")
                    .map(str::to_owned);
                let storage_clone = Arc::clone(&storage);
                let sessions_clone = Arc::clone(&sessions);
                let rt_clone = Arc::clone(&rt);
                let spawned = std::thread::Builder::new()
                    .name("authgate-dialog-register".to_owned())
                    .spawn(move || {
                        let _permit = _permit_check;
                        process_register_submit(
                            &storage_clone,
                            &sessions_clone,
                            &rt_clone,
                            &pending,
                            &password,
                            confirm.as_deref(),
                        );
                    });
                if spawned.is_err() {
                    sessions.clear_pending_busy(connection);
                }
            }
            _ => {}
        }
        Ok(())
    })
}

/// Maximum concurrent off-thread dialog/form auth verifications / brute-force sleeps.
const MAX_AUTH_WORKERS: usize = 32;
/// Maximum simultaneous pre-join Configuration-phase auth holds retained in memory.
const MAX_PENDING_CONFIGURE: usize = 512;
static ACTIVE_AUTH_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Concurrency permit bounding off-thread password hashing/verification workers.
pub(crate) struct AuthWorkerPermit;

impl AuthWorkerPermit {
    pub(crate) fn try_acquire() -> Option<Self> {
        ACTIVE_AUTH_WORKERS
            .try_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
                (n < MAX_AUTH_WORKERS).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for AuthWorkerPermit {
    fn drop(&mut self) {
        let _ = ACTIVE_AUTH_WORKERS.try_update(Ordering::AcqRel, Ordering::Relaxed, |n| {
            Some(n.saturating_sub(1))
        });
    }
}

/// Processes a Login dialog submission off the network thread (BCrypt/Argon2id + brute-force delay).
fn process_login_submit(
    storage: &AuthStorage,
    sessions: &crate::session::SessionManager,
    rt: &crate::RuntimeSnapshot,
    pending: &PendingConfigure,
    password: &str,
    permit: AuthWorkerPermit,
) {
    let conn = pending.connection;
    if password.is_empty() {
        sessions.clear_pending_busy(conn);
        let note = rt.locale.text("dialog.error.empty-login-password", &[]);
        let dlg = build_login_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
        let _ = send_config_dialog(conn, &dlg);
        return;
    }

    let account = match storage.get_by_uuid(pending.uuid) {
        Ok(Some(acc)) => Some(acc),
        Ok(None) => storage.get_by_username(&pending.username).ok().flatten(),
        Err(e) => {
            soulshale_plugin::error!(
                "authgate: login DB error for {}: {e}",
                pending.username
            );
            sessions.remove_pending_configure(conn);
            let _ = send_config_disconnect(
                conn,
                &rt.locale.text("dialog.error.login-data-failed", &[]),
            );
            let _ = raw::network::release_configuration(conn);
            return;
        }
    };

    let Some(account) = account else {
        // Account disappeared or was never registered -> switch to Register dialog.
        sessions.set_pending_screen(conn, PendingDialogScreen::Register);
        sessions.clear_pending_busy(conn);
        let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, None);
        let _ = send_config_dialog(conn, &dlg);
        return;
    };

    if account.requires_registration {
        sessions.set_pending_screen(conn, PendingDialogScreen::ResetNotice);
        sessions.clear_pending_busy(conn);
        let dlg = build_reset_dialog(&rt.locale, &pending.username);
        let _ = send_config_dialog(conn, &dlg);
        return;
    }

    let valid = match verify_password(password, &account.password_hash) {
        Ok(v) => v,
        Err(e) => {
            soulshale_plugin::warn!(
                "authgate: password verify error for {}: {e}",
                pending.username
            );
            false
        }
    };

    let now_ms = now_epoch_ms();
    if valid {
        let target_uuid = StdUuid::parse_str(&account.uuid).unwrap_or(pending.uuid);
        let session_token = rt
            .config
            .session
            .enabled
            .then(|| StdUuid::new_v4().hyphenated().to_string());

        // Opportunistically upgrade legacy hashes to the configured algorithm (SparkLogin parity).
        let target_algo = rt.config.hash_algorithm();
        if needs_rehash(&account.password_hash, target_algo)
            && let Ok((new_hash, hash_type)) =
                hash_password(password, target_algo, rt.config.security.bcrypt_cost_factor)
            && let Err(e) = storage.update_password(&account.uuid, &new_hash, hash_type, false)
        {
            soulshale_plugin::warn!(
                "authgate: failed to upgrade hash for {}: {e}",
                pending.username
            );
        }

        if let Err(e) = storage.record_login(
            target_uuid,
            &pending.username,
            &pending.ip,
            now_ms,
            session_token.as_deref(),
        ) {
            soulshale_plugin::warn!(
                "authgate: failed to update last login for {}: {e}",
                pending.username
            );
        }

        sessions.mark_authenticated(
            pending.uuid,
            pending.username.clone(),
            pending.ip.clone(),
            session_token,
            now_ms,
        );
        sessions.queue_post_join_notice(pending.uuid, "login.status.success");
        sessions.remove_pending_configure(conn);
        let _ = raw::network::release_configuration(conn);
        return;
    }

    // Incorrect password: increment attempts, release global worker permit BEFORE sleeping
    // so concurrent wrong passwords cannot exhaust MAX_AUTH_WORKERS and lock out logins.
    let max_attempts = rt.config.security.max_login_attempts;
    let attempts = sessions.record_pending_attempt(conn, now_ms);
    let _pair_attempts = sessions.record_pair_failure(&pending.ip, &pending.username, now_ms);
    if attempts >= max_attempts {
        drop(permit);
        sessions.remove_pending_configure(conn);
        let msg = rt.locale.text("login.status.too-many-attempts", &[]);
        let _ = send_config_disconnect(conn, &msg);
        let _ = raw::network::release_configuration(conn);
        return;
    }

    // Release the global worker slot before sleeping for brute-force delay.
    drop(permit);
    let delay_ms = rt.config.security.brute_force_delay_ms;
    if delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(delay_ms));
    }

    // Only consume & re-show dialog if the connection is still tracked (not timed out / cancelled).
    if sessions.get_pending_configure(conn).is_none() {
        return;
    }
    sessions.clear_pending_busy(conn);
    let a = attempts.to_string();
    let m = max_attempts.to_string();
    let note = rt.locale.text(
        "login.status.incorrect-password",
        &[("attempts", &a), ("max_attempts", &m)],
    );
    let dlg = build_login_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
    let _ = send_config_dialog(conn, &dlg);
}

/// Processes a Register dialog submission off the network thread.
fn process_register_submit(
    storage: &AuthStorage,
    sessions: &crate::session::SessionManager,
    rt: &crate::RuntimeSnapshot,
    pending: &PendingConfigure,
    password: &str,
    confirm: Option<&str>,
) {
    let conn = pending.connection;
    if password.is_empty() {
        sessions.clear_pending_busy(conn);
        let note = rt.locale.text("dialog.error.empty-register-password", &[]);
        let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
        let _ = send_config_dialog(conn, &dlg);
        return;
    }

    let len = password.chars().count();
    let min = rt.config.registration.min_password_length;
    let max = rt.config.registration.max_password_length;
    if len < min {
        sessions.clear_pending_busy(conn);
        let min_s = min.to_string();
        let max_s = max.to_string();
        let note = rt.locale.text(
            "register.status.password-too-short",
            &[("min", &min_s), ("max", &max_s)],
        );
        let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
        let _ = send_config_dialog(conn, &dlg);
        return;
    }
    if len > max {
        sessions.clear_pending_busy(conn);
        let min_s = min.to_string();
        let max_s = max.to_string();
        let note = rt.locale.text(
            "register.status.password-too-long",
            &[("min", &min_s), ("max", &max_s)],
        );
        let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
        let _ = send_config_dialog(conn, &dlg);
        return;
    }

    if rt.config.registration.require_confirmation_field && confirm != Some(password) {
        sessions.clear_pending_busy(conn);
        let note = rt.locale.text("register.status.passwords-dont-match", &[]);
        let dlg = build_register_dialog(&rt.locale, &pending.username, &rt.config, Some(&note));
        let _ = send_config_dialog(conn, &dlg);
        return;
    }

    // Re-check IP registration limit unless completing an admin-reset account.
    let is_reset = storage
        .get_by_uuid(pending.uuid)
        .ok()
        .flatten()
        .is_some_and(|a| a.requires_registration);
    if !is_reset
        && rt.config.registration.max_accounts_per_ip > 0
        && pending.ip != "unknown"
        && let Ok(count) = storage.count_accounts_for_ip(&pending.ip)
        && count >= rt.config.registration.max_accounts_per_ip
        && rt.config.registration.kick_on_limit
    {
        sessions.remove_pending_configure(conn);
        let msg = rt.locale.text("register.error.ip-limit", &[]);
        let _ = send_config_disconnect(conn, &msg);
        let _ = raw::network::release_configuration(conn);
        return;
    }

    let (hash, hash_type) = match hash_password(
        password,
        rt.config.hash_algorithm(),
        rt.config.security.bcrypt_cost_factor,
    ) {
        Ok(h) => h,
        Err(e) => {
            soulshale_plugin::error!(
                "authgate: registration hash error for {}: {e}",
                pending.username
            );
            sessions.remove_pending_configure(conn);
            let _ = send_config_disconnect(
                conn,
                &rt.locale.text("dialog.error.register-internal", &[]),
            );
            let _ = raw::network::release_configuration(conn);
            return;
        }
    };

    let now_ms = now_epoch_ms();
    let session_token = rt
        .config
        .session
        .enabled
        .then(|| StdUuid::new_v4().hyphenated().to_string());

    if let Err(e) = storage.register_account(
        pending.uuid,
        &pending.username,
        &hash,
        hash_type,
        &pending.ip,
        now_ms,
        session_token.as_deref(),
    ) {
        soulshale_plugin::error!(
            "authgate: registration DB error for {}: {e}",
            pending.username
        );
        sessions.remove_pending_configure(conn);
        let _ = send_config_disconnect(
            conn,
            &rt.locale.text("dialog.error.register-db-failed", &[]),
        );
        let _ = raw::network::release_configuration(conn);
        return;
    }

    sessions.mark_authenticated(
        pending.uuid,
        pending.username.clone(),
        pending.ip.clone(),
        session_token,
        now_ms,
    );
    sessions.queue_post_join_notice(pending.uuid, "register.status.success");
    // Release hold only if pending state still belongs to this connection (avoid double-release).
    if sessions.remove_pending_configure(conn).is_some() {
        let _ = raw::network::release_configuration(conn);
    }
}

/// Disconnects all active configuring connections cleanly on plugin shutdown.
pub fn disconnect_all_pending(plugin: &AuthGate) {
    let rt = plugin.runtime();
    let reason = rt.locale.text("general.shutdown-reload", &[]);
    for pending in plugin.sessions().drain_pending_configure() {
        let _ = send_config_disconnect(pending.connection, &reason);
        let _ = raw::network::release_configuration(pending.connection);
    }
}

/// Starts a cleanup sweep that drops stale `PendingConfigure` entries whose sockets vanished
/// or exceeded `login_timeout_seconds` (when `login_timeout_seconds > 0`).
pub fn start_pending_watchdog(
    sessions: Arc<crate::session::SessionManager>,
    runtime_lock: Arc<parking_lot::RwLock<Arc<crate::RuntimeSnapshot>>>,
) -> Result<TaskId> {
    scheduler::every(Owner::Global, 40, 40, move |_ctx| {
        let rt = Arc::clone(&*runtime_lock.read());
        let timeout_secs = rt.config.security.login_timeout_seconds;
        if timeout_secs == 0 {
            return Ok(());
        }
        let timeout_ms = i64::try_from(timeout_secs.max(60))
            .unwrap_or(60)
            .saturating_mul(1000)
            .saturating_add(5000);
        let now_ms = now_epoch_ms();
        let expired = sessions.drain_expired_pending_configure(now_ms, timeout_ms);
        for pending in expired {
            let secs = timeout_secs.max(60).to_string();
            let _ = send_config_disconnect(
                pending.connection,
                &rt.locale.text("login.status.timeout", &[("seconds", &secs)]),
            );
            let _ = raw::network::release_configuration(pending.connection);
        }
        Ok(())
    })
}

/// Lightweight handle storing the registered packet listener id for cleanup on disable.
#[derive(Debug, Default)]
pub struct DialogListenerHandle {
    listener_id: Mutex<Option<u64>>,
}

impl DialogListenerHandle {
    /// Records the subscribed listener handle.
    pub fn set(&self, id: u64) {
        *self.listener_id.lock() = Some(id);
    }

    /// Unsubscribes the packet listener if registered.
    pub fn unsubscribe(&self) {
        if let Some(id) = self.listener_id.lock().take() {
            let _ = raw::network::unsubscribe(id);
        }
    }
}
