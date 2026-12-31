//! Native Bedrock Form authentication flow via `soulshale.bedrock`.
//!
//! Uses `raw::bedrock::player` to detect Bedrock clients entering `PlayerJoin` (since
//! `PlayerConfigure` never fires for Bedrock), `raw::bedrock::send_form` to present native
//! `custom_form` (Login / Register) and `modal` (Account Reset Notice) screens, and
//! `event::BedrockFormResponse` to process submissions off-thread with the shared
//! `AuthWorkerPermit` semaphore. Existing freeze guards and `/login` / `/register` commands
//! remain active as a safety net while unauthenticated.

use std::sync::Arc;
use std::time::Duration;

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use serde_json::{Value, json};
use soulshale_plugin::abi::bedrock::form_limits;
use soulshale_plugin::ErrorCode;
use soulshale_plugin::prelude::*;
use soulshale_plugin::raw;
use uuid::Uuid as StdUuid;

use crate::AuthGate;
use crate::RuntimeSnapshot;
use crate::config::SparkLoginConfig;
use crate::crypto::{hash_password, needs_rehash, verify_password};
use crate::dialog::AuthWorkerPermit;
use crate::locale::LocaleRegistry;
use crate::session::{SessionManager, now_epoch_ms};
use crate::storage::AuthStorage;

/// Active native Bedrock form screen displayed to an unauthenticated player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BedrockFormKind {
    /// Returning player login (`custom_form` with 1 password input).
    Login,
    /// New player or post-reset registration (`custom_form` with 1 or 2 password inputs).
    Register,
    /// One-step notice before registering after an admin account reset (`modal`).
    ResetNotice,
}

/// Tracks an in-flight Bedrock auth form returned by `raw::bedrock::send_form`.
#[derive(Clone, Debug)]
pub struct PendingBedrockForm {
    /// Form id assigned by `soulshale.bedrock`.
    pub form_id: u32,
    /// Player Java UUID.
    pub uuid: StdUuid,
    /// Player username.
    pub username: String,
    /// Normalized IP address.
    pub ip: String,
    /// Screen type expected in the JSON response payload.
    pub kind: BedrockFormKind,
    /// Whether the form included the `confirm_password` input (for `Register`).
    pub require_confirm: bool,
    /// Whether an off-thread verification worker is currently running for this player.
    pub busy: bool,
}

/// Decoded answer payload from a Bedrock `custom_form` or `modal` submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedBedrockResponse {
    /// Player dismissed/closed the form without answering (`closed == true` or `data == "null"`).
    Closed,
    /// Login form submitted a password string.
    Login {
        /// Entered password.
        password: String,
    },
    /// Register form submitted password and optional confirmation password.
    Register {
        /// Chosen password.
        password: String,
        /// Optional confirmation input when `require_confirm` is enabled.
        confirm: Option<String>,
    },
    /// Reset notice modal answered (`true` = Continue, `false` = Quit).
    ResetChoice {
        /// Whether the player chose the primary Continue button.
        accepted: bool,
    },
}

fn std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

fn abi_uuid(id: StdUuid) -> Uuid {
    uuid_from_bytes(*id.as_bytes())
}

/// Strips MiniMessage `<tags>` and converts `&` color codes to `§` for Bedrock form JSON text.
#[must_use]
pub fn format_bedrock_text(input: &str) -> String {
    let mut stripped = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '<' {
            let mut tag = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
                tag.push(inner);
            }
            if !closed {
                stripped.push('<');
                stripped.push_str(&tag);
            }
        } else {
            stripped.push(ch);
        }
    }

    let mut out = String::with_capacity(stripped.len());
    let mut iter = stripped.chars().peekable();
    while let Some(ch) = iter.next() {
        if ch == '&'
            && let Some(&code) = iter.peek()
            && matches!(
                code.to_ascii_lowercase(),
                '0'..='9' | 'a'..='f' | 'k'..='o' | 'r'
            )
        {
            out.push('§');
            out.push(code);
            iter.next();
        } else {
            out.push(ch);
        }
    }
    out
}

fn locale_bedrock(locale: &LocaleRegistry, key: &str, vars: &[(&str, &str)]) -> String {
    format_bedrock_text(&locale.format(key, vars))
}

/// Returns `true` when `player` joined through the server's Bedrock frontend.
#[must_use]
pub fn is_bedrock_player(player: Uuid) -> bool {
    let mut found = false;
    let res = raw::bedrock::player(player, &mut |_info| {
        found = true;
    });
    res.is_ok() && found
}

/// Builds a native Bedrock `custom_form` JSON string for Login.
#[must_use]
pub fn build_login_form_json(
    locale: &LocaleRegistry,
    username: &str,
    status_note: Option<&str>,
) -> String {
    let title = locale_bedrock(locale, "login.dialog.title", &[("player", username)]);
    let body = locale_bedrock(locale, "login.dialog.body", &[("player", username)]);
    let pass_label = locale_bedrock(locale, "login.dialog.password-label", &[("player", username)]);

    let mut content = vec![json!({
        "type": "label",
        "text": body,
    })];
    if let Some(note) = status_note
        && !note.is_empty()
    {
        content.push(json!({
            "type": "label",
            "text": format_bedrock_text(note),
        }));
    }
    content.push(json!({
        "type": "input",
        "text": pass_label,
        "placeholder": "",
        "default": "",
    }));

    json!({
        "type": "custom_form",
        "title": title,
        "content": content,
    })
    .to_string()
}

/// Builds a native Bedrock `custom_form` JSON string for Register.
#[must_use]
pub fn build_register_form_json(
    locale: &LocaleRegistry,
    username: &str,
    config: &SparkLoginConfig,
    status_note: Option<&str>,
) -> String {
    let min_s = config.registration.min_password_length.to_string();
    let max_s = config.registration.max_password_length.to_string();
    let vars = [("player", username), ("min", &min_s), ("max", &max_s)];

    let title = locale_bedrock(locale, "register.dialog.title", &vars);
    let body = locale_bedrock(locale, "register.dialog.body", &vars);
    let pass_label = locale_bedrock(locale, "register.dialog.password-label", &vars);

    let mut content = vec![json!({
        "type": "label",
        "text": body,
    })];
    if let Some(note) = status_note
        && !note.is_empty()
    {
        content.push(json!({
            "type": "label",
            "text": format_bedrock_text(note),
        }));
    }
    content.push(json!({
        "type": "input",
        "text": pass_label,
        "placeholder": "",
        "default": "",
    }));
    if config.registration.require_confirmation_field {
        let confirm_label = locale_bedrock(locale, "register.dialog.confirm-label", &vars);
        content.push(json!({
            "type": "input",
            "text": confirm_label,
            "placeholder": "",
            "default": "",
        }));
    }

    json!({
        "type": "custom_form",
        "title": title,
        "content": content,
    })
    .to_string()
}

/// Builds a native Bedrock `modal` JSON string for the Account Reset Detected notice.
#[must_use]
pub fn build_reset_form_json(locale: &LocaleRegistry, username: &str) -> String {
    let vars = [("player", username)];
    let title = locale_bedrock(locale, "reset.dialog.title", &vars);
    let content = locale_bedrock(locale, "reset.dialog.body", &vars);
    let button1 = locale_bedrock(locale, "reset.dialog.continue-button", &vars);
    let button2 = locale_bedrock(locale, "login.dialog.cancel-button", &vars);

    json!({
        "type": "modal",
        "title": title,
        "content": content,
        "button1": button1,
        "button2": button2,
    })
    .to_string()
}

/// Parses a `FormResponseEvent` payload according to the Bedrock form protocol.
///
/// For `custom_form`, leading `label` elements yield `null` in the response JSON array, so
/// we extract only string values in order (password, optional confirm).
#[must_use]
pub fn parse_bedrock_form_response(
    kind: BedrockFormKind,
    require_confirm: bool,
    closed: bool,
    data: &str,
) -> Option<ParsedBedrockResponse> {
    if closed {
        return Some(ParsedBedrockResponse::Closed);
    }
    let trimmed = data.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Some(ParsedBedrockResponse::Closed);
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    match kind {
        BedrockFormKind::ResetNotice => value
            .as_bool()
            .map(|accepted| ParsedBedrockResponse::ResetChoice { accepted }),
        BedrockFormKind::Login => {
            let arr = value.as_array()?;
            let mut inputs = arr.iter().filter_map(Value::as_str);
            let password = inputs.next().unwrap_or("").to_owned();
            Some(ParsedBedrockResponse::Login { password })
        }
        BedrockFormKind::Register => {
            let arr = value.as_array()?;
            let mut inputs = arr.iter().filter_map(Value::as_str);
            let password = inputs.next().unwrap_or("").to_owned();
            let confirm = if require_confirm {
                inputs.next().map(str::to_owned)
            } else {
                None
            };
            Some(ParsedBedrockResponse::Register { password, confirm })
        }
    }
}

/// Sends a native Bedrock auth form (`Login`, `Register`, or `ResetNotice`) and tracks its id.
///
/// Returns `Ok(true)` if the form was delivered, `Ok(false)` if the player is not a Bedrock client
/// (`NOT_FOUND`), or `Err` on transport/validation failure.
pub fn send_bedrock_auth_form(
    sessions: &SessionManager,
    rt: &RuntimeSnapshot,
    uuid: StdUuid,
    username: &str,
    ip: &str,
    kind: BedrockFormKind,
    status_note: Option<&str>,
) -> Result<bool> {
    let require_confirm = rt.config.registration.require_confirmation_field;
    let payload = match kind {
        BedrockFormKind::Login => build_login_form_json(&rt.locale, username, status_note),
        BedrockFormKind::Register => {
            build_register_form_json(&rt.locale, username, &rt.config, status_note)
        }
        BedrockFormKind::ResetNotice => build_reset_form_json(&rt.locale, username),
    };
    if payload.len() > form_limits::MAX_FORM_JSON as usize {
        return Err(Error::msg("bedrock auth form JSON exceeds MAX_FORM_JSON"));
    }

    match raw::bedrock::send_form(abi_uuid(uuid), &payload) {
        Ok(form_id) => {
            sessions.insert_pending_bedrock_form(PendingBedrockForm {
                form_id,
                uuid,
                username: username.to_owned(),
                ip: ip.to_owned(),
                kind,
                require_confirm,
                busy: false,
            });
            Ok(true)
        }
        Err(e) if e.code() == ErrorCode::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Handles `event::BedrockFormResponse` (runs on the global owner).
pub fn handle_form_response(plugin: &AuthGate, ev: &event::FormResponseEvent<'_>) {
    let form_id = ev.form();
    let player_raw = ev.player();
    let player_uuid = std_uuid(player_raw);
    let Some(pending) = plugin.sessions().get_pending_bedrock_form(form_id) else {
        // Belongs to another plugin's Bedrock form — ignore.
        return;
    };
    if pending.uuid != player_uuid {
        return;
    }

    let rt = plugin.runtime();
    let Some(parsed) = parse_bedrock_form_response(
        pending.kind,
        pending.require_confirm,
        ev.closed(),
        ev.data(),
    ) else {
        plugin.sessions().remove_pending_bedrock_form(form_id);
        let note = rt.locale.format("login.reminder.chat", &[]);
        let _ = send_bedrock_auth_form(
            plugin.sessions(),
            &rt,
            player_uuid,
            &pending.username,
            &pending.ip,
            pending.kind,
            Some(&note),
        );
        return;
    };

    match parsed {
        ParsedBedrockResponse::Closed => {
            plugin.sessions().remove_pending_bedrock_form(form_id);
            plugin.sessions().remove(player_uuid);
            let _ = Player::new(player_raw).kick(rt.locale.text("general.canceled", &[]));
        }
        ParsedBedrockResponse::ResetChoice { accepted } => {
            plugin.sessions().remove_pending_bedrock_form(form_id);
            if !accepted {
                plugin.sessions().remove(player_uuid);
                let _ = Player::new(player_raw).kick(rt.locale.text("general.canceled", &[]));
                return;
            }
            if let Err(e) = send_bedrock_auth_form(
                plugin.sessions(),
                &rt,
                player_uuid,
                &pending.username,
                &pending.ip,
                BedrockFormKind::Register,
                None,
            ) {
                soulshale_plugin::warn!(
                    "authgate: failed to send Bedrock register form after reset for {}: {e}",
                    pending.username
                );
            }
        }
        ParsedBedrockResponse::Login { password } => {
            if !plugin.sessions().try_mark_bedrock_form_busy(form_id) {
                return;
            }
            let Some(permit) = AuthWorkerPermit::try_acquire() else {
                plugin.sessions().remove_pending_bedrock_form(form_id);
                let note = rt.locale.format("dialog.error.server-busy", &[]);
                let _ = send_bedrock_auth_form(
                    plugin.sessions(),
                    &rt,
                    player_uuid,
                    &pending.username,
                    &pending.ip,
                    BedrockFormKind::Login,
                    Some(&note),
                );
                return;
            };
            plugin.sessions().remove_pending_bedrock_form(form_id);
            let username = pending.username.clone();
            let storage = Arc::clone(plugin.storage());
            let sessions = Arc::clone(plugin.sessions());
            let spawned = std::thread::Builder::new()
                .name("authgate-bedrock-login".to_owned())
                .spawn(move || {
                    process_bedrock_login(&storage, &sessions, &rt, &pending, &password, permit);
                });
            if spawned.is_err() {
                soulshale_plugin::warn!(
                    "authgate: failed to spawn Bedrock login worker for {username}"
                );
            }
        }
        ParsedBedrockResponse::Register { password, confirm } => {
            if !plugin.sessions().try_mark_bedrock_form_busy(form_id) {
                return;
            }
            let Some(permit) = AuthWorkerPermit::try_acquire() else {
                plugin.sessions().remove_pending_bedrock_form(form_id);
                let note = rt.locale.format("dialog.error.server-busy", &[]);
                let _ = send_bedrock_auth_form(
                    plugin.sessions(),
                    &rt,
                    player_uuid,
                    &pending.username,
                    &pending.ip,
                    BedrockFormKind::Register,
                    Some(&note),
                );
                return;
            };
            plugin.sessions().remove_pending_bedrock_form(form_id);
            let username = pending.username.clone();
            let storage = Arc::clone(plugin.storage());
            let sessions = Arc::clone(plugin.sessions());
            let spawned = std::thread::Builder::new()
                .name("authgate-bedrock-register".to_owned())
                .spawn(move || {
                    let _permit = permit;
                    process_bedrock_register(
                        &storage,
                        &sessions,
                        &rt,
                        &pending,
                        &password,
                        confirm.as_deref(),
                    );
                });
            if spawned.is_err() {
                soulshale_plugin::warn!(
                    "authgate: failed to spawn Bedrock register worker for {username}"
                );
            }
        }
    }
}

fn process_bedrock_login(
    storage: &AuthStorage,
    sessions: &SessionManager,
    rt: &RuntimeSnapshot,
    pending: &PendingBedrockForm,
    password: &str,
    permit: crate::dialog::AuthWorkerPermit,
) {
    let player = Player::new(abi_uuid(pending.uuid));
    if !sessions.is_frozen(pending.uuid) {
        return;
    }
    if password.is_empty() {
        let note = rt.locale.format("dialog.error.empty-login-password", &[]);
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Login,
            Some(&note),
        );
        return;
    }

    let account = match storage.get_by_uuid(pending.uuid) {
        Ok(Some(acc)) => Some(acc),
        Ok(None) => storage.get_by_username(&pending.username).ok().flatten(),
        Err(e) => {
            soulshale_plugin::error!(
                "authgate: Bedrock login DB error for {}: {e}",
                pending.username
            );
            sessions.remove(pending.uuid);
            let _ = player.kick(rt.locale.text("dialog.error.login-data-failed", &[]));
            return;
        }
    };

    let Some(account) = account else {
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Register,
            None,
        );
        return;
    };

    if account.requires_registration {
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::ResetNotice,
            None,
        );
        return;
    }

    let valid = match verify_password(password, &account.password_hash) {
        Ok(v) => v,
        Err(e) => {
            soulshale_plugin::warn!(
                "authgate: Bedrock password verify error for {}: {e}",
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

        let target_algo = rt.config.hash_algorithm();
        if needs_rehash(&account.password_hash, target_algo)
            && let Ok((new_hash, hash_type)) =
                hash_password(password, target_algo, rt.config.security.bcrypt_cost_factor)
            && let Err(e) = storage.update_password(&account.uuid, &new_hash, hash_type, false)
        {
            soulshale_plugin::warn!(
                "authgate: failed to upgrade hash for Bedrock user {}: {e}",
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
                "authgate: failed to update last login for Bedrock user {}: {e}",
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
        let _ = player.send(rt.locale.text("login.status.success", &[]));
        return;
    }

    let max_attempts = rt.config.security.max_login_attempts;
    let (attempts, exceeded) = sessions.record_failed_attempt(pending.uuid, max_attempts, now_ms);
    let _pair_attempts = sessions.record_pair_failure(&pending.ip, &pending.username, now_ms);
    if exceeded {
        drop(permit);
        sessions.remove(pending.uuid);
        let _ = player.kick(rt.locale.text("login.status.too-many-attempts", &[]));
        return;
    }

    drop(permit);
    let delay_ms = rt.config.security.brute_force_delay_ms;
    if delay_ms > 0 {
        std::thread::sleep(Duration::from_millis(delay_ms));
    }
    if !sessions.is_frozen(pending.uuid) {
        return;
    }
    let a = attempts.to_string();
    let m = max_attempts.to_string();
    let note = rt.locale.format(
        "login.status.incorrect-password",
        &[("attempts", &a), ("max_attempts", &m)],
    );
    let _ = send_bedrock_auth_form(
        sessions,
        rt,
        pending.uuid,
        &pending.username,
        &pending.ip,
        BedrockFormKind::Login,
        Some(&note),
    );
}

fn process_bedrock_register(
    storage: &AuthStorage,
    sessions: &SessionManager,
    rt: &RuntimeSnapshot,
    pending: &PendingBedrockForm,
    password: &str,
    confirm: Option<&str>,
) {
    let player = Player::new(abi_uuid(pending.uuid));
    if !sessions.is_frozen(pending.uuid) {
        return;
    }
    if password.is_empty() {
        let note = rt.locale.format("dialog.error.empty-register-password", &[]);
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Register,
            Some(&note),
        );
        return;
    }

    let len = password.chars().count();
    let min = rt.config.registration.min_password_length;
    let max = rt.config.registration.max_password_length;
    if len < min {
        let min_s = min.to_string();
        let max_s = max.to_string();
        let note = rt.locale.format(
            "register.status.password-too-short",
            &[("min", &min_s), ("max", &max_s)],
        );
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Register,
            Some(&note),
        );
        return;
    }
    if len > max {
        let min_s = min.to_string();
        let max_s = max.to_string();
        let note = rt.locale.format(
            "register.status.password-too-long",
            &[("min", &min_s), ("max", &max_s)],
        );
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Register,
            Some(&note),
        );
        return;
    }

    if rt.config.registration.require_confirmation_field && confirm != Some(password) {
        let note = rt.locale.format("register.status.passwords-dont-match", &[]);
        let _ = send_bedrock_auth_form(
            sessions,
            rt,
            pending.uuid,
            &pending.username,
            &pending.ip,
            BedrockFormKind::Register,
            Some(&note),
        );
        return;
    }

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
        sessions.remove(pending.uuid);
        let _ = player.kick(rt.locale.text("register.error.ip-limit", &[]));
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
                "authgate: Bedrock registration hash error for {}: {e}",
                pending.username
            );
            sessions.remove(pending.uuid);
            let _ = player.kick(rt.locale.text("dialog.error.register-internal", &[]));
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
            "authgate: Bedrock registration DB error for {}: {e}",
            pending.username
        );
        sessions.remove(pending.uuid);
        let _ = player.kick(rt.locale.text("dialog.error.register-db-failed", &[]));
        return;
    }

    sessions.mark_authenticated(
        pending.uuid,
        pending.username.clone(),
        pending.ip.clone(),
        session_token,
        now_ms,
    );
    let _ = player.send(rt.locale.text("register.status.success", &[]));
}
