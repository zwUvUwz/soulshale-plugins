//! Commands and permissions for `authgate` (1:1 `SparkLogin 2.0.0` parity):
//! - `/sparklogin [reload|unregister <user>|resetpassword <user> [newpass]|info <user>|migrate]` (`sparklogin.admin`)
//!   (plus aliases `/ag`, `/authgate`)
//! - `/changepassword <old> <new> <confirm>` (`sparklogin.player`)
//! - `/accounts [player]` (`sparklogin.player`; other player requires `sparklogin.admin`)
//! - Legacy `/login` (`/l`) and `/register` (`/reg`) are kept strictly for Bedrock / pre-1.21.6
//!   clients that cannot display pre-join Configuration dialogs (Java 1.21.6+ authenticate in the
//!   pre-join Configuration dialog before entering the world).

use std::path::PathBuf;

use abi_support::ffi::{uuid_from_bytes, uuid_to_bytes};
use chrono::{DateTime, Utc};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Invocation, Sender};
use uuid::Uuid as StdUuid;

use crate::AuthGate;
use crate::config::SparkLoginConfig;
use crate::crypto::{hash_password, verify_password};
use crate::error::AuthGateError;
use crate::guard::send_auth_prompt;
use crate::locale::render_text;
use crate::session::{SessionManager, now_epoch_ms};
use crate::storage::{AccountRecord, AuthStorage, IpAccountEntry};

/// Player-level permission node (`changepassword`, `accounts`).
pub const PERM_PLAYER: &str = "sparklogin.player";
/// Admin-level permission node (`/sparklogin ...`, `/accounts <other>`).
pub const PERM_ADMIN: &str = "sparklogin.admin";

/// All permission nodes registered by `authgate`.
pub const ALL_PERMISSIONS: [(&str, PermissionDefault); 2] = [
    (PERM_PLAYER, PermissionDefault::True),
    (PERM_ADMIN, PermissionDefault::Op),
];

fn std_uuid(raw: Uuid) -> StdUuid {
    StdUuid::from_bytes(uuid_to_bytes(raw))
}

fn abi_uuid(id: StdUuid) -> Uuid {
    uuid_from_bytes(*id.as_bytes())
}

/// Registers all permission nodes with the Soulshale host.
pub fn register_permissions(load: &mut Load<AuthGate, soulshale_plugin::Concurrent>) -> Result<()> {
    for (node, default) in ALL_PERMISSIONS {
        load.permission(node, default)?;
    }
    Ok(())
}

/// Registers metadata for all `sparklogin.*` permission nodes with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg(PERM_PLAYER, "Đổi mật khẩu và xem tài khoản cá nhân", "Change password and view own accounts", "/ag", 1);
    reg(PERM_ADMIN, "Quản trị tài khoản và tải lại AuthGate", "Administer accounts and reload AuthGate", "/ag", 2);
}

/// Registers all command trees (`/ag`, `/authgate`, `/changepassword`, `/accounts`, and legacy `/login`/`/register` fallback for Bedrock / pre-1.21.6 clients).
pub fn register_commands(load: &mut Load<AuthGate, soulshale_plugin::Concurrent>) -> Result<()> {
    type Cmd = Command<AuthGate, soulshale_plugin::Concurrent>;

    for alias in ["login", "l"] {
        load.command(
            Cmd::literal(alias)
                .executes(|plugin, _ctx, inv| {
                    let rt = plugin.runtime();
                    if let Sender::Player(raw_uuid) = inv.sender()
                        && plugin.sessions().is_authenticated(std_uuid(raw_uuid))
                    {
                        inv.reply(&rt.locale.text("login.status.already-authenticated", &[]))?;
                        return Ok(0);
                    }
                    inv.reply(&rt.locale.text("login.reminder.chat", &[]))?;
                    Ok(0)
                })
                .then(
                    Cmd::argument("password", ArgType::GreedyString)
                        .executes(|plugin, _ctx, inv| handle_login(plugin, inv)),
                ),
        )?;
    }

    for alias in ["register", "reg"] {
        load.command(
            Cmd::literal(alias)
                .executes(|plugin, _ctx, inv| {
                    let rt = plugin.runtime();
                    if let Sender::Player(raw_uuid) = inv.sender()
                        && plugin.sessions().is_authenticated(std_uuid(raw_uuid))
                    {
                        inv.reply(&rt.locale.text("login.status.already-authenticated", &[]))?;
                        return Ok(0);
                    }
                    inv.reply(&rt.locale.text("register.reminder.chat", &[]))?;
                    Ok(0)
                })
                .then(
                    Cmd::argument("args", ArgType::GreedyString)
                        .executes(|plugin, _ctx, inv| handle_register(plugin, inv)),
                ),
        )?;
    }

    load.command(
        Cmd::literal("changepassword")
            .requires(PERM_PLAYER)
            .executes(|plugin, _ctx, inv| {
                let rt = plugin.runtime();
                inv.reply(&rt.locale.text("changepassword.usage", &[]))?;
                Ok(0)
            })
            .then(
                Cmd::argument("args", ArgType::GreedyString)
                    .executes(|plugin, _ctx, inv| handle_changepassword(plugin, inv)),
            ),
    )?;

    load.command(
        Cmd::literal("accounts")
            .requires(PERM_PLAYER)
            .executes(|plugin, _ctx, inv| handle_accounts(plugin, inv, None))
            .then(
                Cmd::argument("player", ArgType::Word).executes(|plugin, _ctx, inv| {
                    let target = inv.string("player");
                    handle_accounts(plugin, inv, target)
                }),
            ),
    )?;

    for admin_alias in ["ag", "authgate"] {
        load.command(
            Cmd::literal(admin_alias)
                .requires(PERM_ADMIN)
                .executes(|plugin, _ctx, inv| handle_admin_overview(plugin, inv))
                .then(
                    Cmd::literal("reload")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_admin_reload(plugin, inv)),
                )
                .then(
                    Cmd::literal("unregister")
                        .requires(PERM_ADMIN)
                        .then(
                            Cmd::argument("user", ArgType::Word)
                                .executes(|plugin, _ctx, inv| handle_admin_unregister(plugin, inv)),
                        ),
                )
                .then(
                    Cmd::literal("resetpassword")
                        .requires(PERM_ADMIN)
                        .then(
                            Cmd::argument("user", ArgType::Word)
                                .executes(|plugin, _ctx, inv| handle_admin_resetpassword_flag(plugin, inv))
                                .then(
                                    Cmd::argument("newpass", ArgType::GreedyString).executes(
                                        |plugin, _ctx, inv| handle_admin_resetpassword(plugin, inv),
                                    ),
                                ),
                        ),
                )
                .then(
                    Cmd::literal("info")
                        .requires(PERM_ADMIN)
                        .then(
                            Cmd::argument("user", ArgType::Word)
                                .executes(|plugin, _ctx, inv| handle_admin_info(plugin, inv)),
                        ),
                )
                .then(
                    Cmd::literal("migrate")
                        .requires(PERM_ADMIN)
                        .executes(|plugin, _ctx, inv| handle_admin_migrate(plugin, inv)),
                ),
        )?;
    }

    Ok(())
}

/// Pure outcome of a `/login` attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginOutcome {
    /// Authenticated cleanly.
    Success,
    /// Wrong password; player remains connected with remaining attempts.
    WrongPassword {
        /// Attempts consumed so far.
        attempts: u32,
        /// Configured maximum attempts.
        max_attempts: u32,
    },
    /// Wrong password and maximum attempts reached; caller must kick the player.
    KickTooManyAttempts,
}

/// Pure outcome of a `/register` attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegisterOutcome {
    /// Account registered and authenticated cleanly.
    Success {
        /// `true` if IP limit was exceeded while `kick_on_limit` is `false` (warn user).
        ip_limit_warning: bool,
    },
    /// IP limit exceeded and `kick_on_limit` is `true`; caller must kick the player.
    KickIpLimit,
}

/// Validates password length against `config.registration`.
pub fn validate_password_length(
    password: &str,
    config: &SparkLoginConfig,
) -> std::result::Result<(), AuthGateError> {
    let len = password.chars().count();
    if len < config.registration.min_password_length {
        return Err(AuthGateError::PasswordTooShort {
            min: config.registration.min_password_length,
        });
    }
    if len > config.registration.max_password_length {
        return Err(AuthGateError::PasswordTooLong {
            max: config.registration.max_password_length,
        });
    }
    Ok(())
}

/// Core `/login` logic decoupled from Soulshale host handles for unit testability.
#[allow(clippy::too_many_arguments)]
pub fn execute_login(
    storage: &AuthStorage,
    sessions: &SessionManager,
    config: &SparkLoginConfig,
    uuid: StdUuid,
    username: &str,
    ip: &str,
    password: &str,
    now_ms: i64,
) -> std::result::Result<LoginOutcome, AuthGateError> {
    if sessions.is_authenticated(uuid) {
        return Err(AuthGateError::AlreadyAuthenticated);
    }
    if sessions.is_in_cooldown(uuid, config.security.brute_force_delay_ms, now_ms)
        || sessions.is_pair_in_cooldown(ip, username, config.security.brute_force_delay_ms, now_ms)
    {
        return Err(AuthGateError::BruteForceCooldown);
    }
    let account = storage
        .get_by_uuid(uuid)?
        .or(storage.get_by_username(username)?);
    let Some(account) = account else {
        return Err(AuthGateError::AccountNotFound(username.to_owned()));
    };
    if account.requires_registration {
        return Err(AuthGateError::AccountNotFound(username.to_owned()));
    }

    let valid = verify_password(password, &account.password_hash)?;
    if !valid {
        let (attempts, exceeded) =
            sessions.record_failed_attempt(uuid, config.security.max_login_attempts, now_ms);
        let pair_attempts = sessions.record_pair_failure(ip, username, now_ms);
        if exceeded || pair_attempts >= config.security.max_login_attempts {
            sessions.remove(uuid);
            return Ok(LoginOutcome::KickTooManyAttempts);
        }
        return Ok(LoginOutcome::WrongPassword {
            attempts,
            max_attempts: config.security.max_login_attempts,
        });
    }
    sessions.clear_pair_failures(ip, username);

    let session_token = config
        .session
        .enabled
        .then(|| StdUuid::new_v4().hyphenated().to_string());
    let target_uuid = StdUuid::parse_str(&account.uuid).unwrap_or(uuid);
    storage.record_login(target_uuid, username, ip, now_ms, session_token.as_deref())?;
    sessions.mark_authenticated(uuid, username.to_owned(), ip.to_owned(), session_token, now_ms);
    Ok(LoginOutcome::Success)
}

/// Core `/register` logic decoupled from Soulshale host handles for unit testability.
#[allow(clippy::too_many_arguments)]
pub fn execute_register(
    storage: &AuthStorage,
    sessions: &SessionManager,
    config: &SparkLoginConfig,
    uuid: StdUuid,
    username: &str,
    ip: &str,
    password: &str,
    confirm: Option<&str>,
    now_ms: i64,
) -> std::result::Result<RegisterOutcome, AuthGateError> {
    if sessions.is_authenticated(uuid) {
        return Err(AuthGateError::AlreadyAuthenticated);
    }

    let existing = storage.get_by_uuid(uuid)?;
    let is_reset_account = match existing {
        Some(ref acc) if !acc.requires_registration => {
            return Err(AuthGateError::AccountAlreadyExists(username.to_owned()));
        }
        Some(_) => true,
        None => false,
    };

    if config.registration.require_confirmation_field {
        match confirm {
            Some(c) if c == password => {}
            _ => return Err(AuthGateError::PasswordsDoNotMatch),
        }
    } else if let Some(c) = confirm
        && c != password
    {
        return Err(AuthGateError::PasswordsDoNotMatch);
    }

    validate_password_length(password, config)?;

    let mut ip_limit_warning = false;
    if !is_reset_account && config.registration.max_accounts_per_ip > 0 {
        let count = storage.count_accounts_for_ip(ip)?;
        if count >= config.registration.max_accounts_per_ip {
            if config.registration.kick_on_limit {
                sessions.remove(uuid);
                return Ok(RegisterOutcome::KickIpLimit);
            }
            ip_limit_warning = true;
        }
    }

    let (encoded_hash, hash_type) = hash_password(
        password,
        config.hash_algorithm(),
        config.security.bcrypt_cost_factor,
    )?;
    let session_token = config
        .session
        .enabled
        .then(|| StdUuid::new_v4().hyphenated().to_string());

    storage.register_account(
        uuid,
        username,
        &encoded_hash,
        hash_type,
        ip,
        now_ms,
        session_token.as_deref(),
    )?;
    sessions.mark_authenticated(uuid, username.to_owned(), ip.to_owned(), session_token, now_ms);
    Ok(RegisterOutcome::Success { ip_limit_warning })
}

/// Core `/changepassword` logic.
pub fn execute_change_password(
    storage: &AuthStorage,
    sessions: &SessionManager,
    config: &SparkLoginConfig,
    uuid: StdUuid,
    old_password: &str,
    new_password: &str,
    confirm_password: &str,
) -> std::result::Result<(), AuthGateError> {
    if !sessions.is_authenticated(uuid) {
        return Err(AuthGateError::NotAuthenticated);
    }
    if new_password != confirm_password {
        return Err(AuthGateError::PasswordsDoNotMatch);
    }
    validate_password_length(new_password, config)?;

    let Some(account) = storage.get_by_uuid(uuid)? else {
        return Err(AuthGateError::AccountNotFound(uuid.hyphenated().to_string()));
    };
    let now_ms = crate::session::now_epoch_ms();
    let ip = sessions
        .get(uuid)
        .map(|s| s.ip)
        .unwrap_or_else(|| "unknown".to_owned());
    if sessions.is_pair_in_cooldown(&ip, &account.username, config.security.brute_force_delay_ms, now_ms) {
        return Err(AuthGateError::BruteForceCooldown);
    }
    if !verify_password(old_password, &account.password_hash)? {
        sessions.record_pair_failure(&ip, &account.username, now_ms);
        return Err(AuthGateError::InvalidPassword);
    }
    sessions.clear_pair_failures(&ip, &account.username);

    let (new_hash, hash_type) = hash_password(
        new_password,
        config.hash_algorithm(),
        config.security.bcrypt_cost_factor,
    )?;
    storage.update_password(&account.uuid, &new_hash, hash_type, false)?;
    Ok(())
}

/// Core `/sparklogin resetpassword <user> <newpass>` logic.
pub fn execute_admin_reset_password(
    storage: &AuthStorage,
    config: &SparkLoginConfig,
    target_username: &str,
    new_password: &str,
) -> std::result::Result<(AccountRecord, &'static str), AuthGateError> {
    validate_password_length(new_password, config)?;
    let Some(account) = storage.get_by_username(target_username)? else {
        return Err(AuthGateError::AccountNotFound(target_username.to_owned()));
    };
    let (new_hash, hash_type) = hash_password(
        new_password,
        config.hash_algorithm(),
        config.security.bcrypt_cost_factor,
    )?;
    storage.update_password(&account.uuid, &new_hash, hash_type, true)?;
    Ok((account, hash_type))
}

/// Queries IP and associated accounts for `/accounts [player]`.
pub fn query_accounts_for_ip(
    storage: &AuthStorage,
    ip: &str,
) -> std::result::Result<Vec<IpAccountEntry>, AuthGateError> {
    storage.list_accounts_for_ip(ip)
}

/// Formats a Unix epoch milliseconds timestamp as UTC ISO-8601 string.
pub fn format_epoch_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map_or_else(|| ms.to_string(), |dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
}

fn handle_login(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&rt.locale.text("general.players-only", &[]))?;
        return Ok(0);
    };
    let player = Player::new(raw_uuid);
    let uuid = std_uuid(raw_uuid);
    let password = inv.string("password").unwrap_or("").trim();
    if password.is_empty() {
        inv.reply(&rt.locale.text("login.reminder.chat", &[]))?;
        return Ok(0);
    }
    let state = plugin.sessions().get(uuid);
    let username = state
        .as_ref()
        .map(|s| s.username.clone())
        .or_else(|| player.name().ok())
        .unwrap_or_else(|| uuid.hyphenated().to_string());
    let ip = state
        .as_ref()
        .map(|s| s.ip.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    match execute_login(
        plugin.storage(),
        plugin.sessions(),
        &rt.config,
        uuid,
        &username,
        &ip,
        password,
        now_epoch_ms(),
    ) {
        Ok(LoginOutcome::Success) => {
            let empty = Text::plain("");
            let _ = player.title(&empty, &empty, 0, 1, 0);
            let _ = player.action_bar(Text::plain(""));
            inv.reply(&rt.locale.text("login.status.success", &[]))?;
            Ok(1)
        }
        Ok(LoginOutcome::WrongPassword {
            attempts,
            max_attempts,
        }) => {
            let a = attempts.to_string();
            let m = max_attempts.to_string();
            inv.reply(&rt.locale.text(
                "login.status.incorrect-password",
                &[("attempts", &a), ("max_attempts", &m)],
            ))?;
            Ok(0)
        }
        Ok(LoginOutcome::KickTooManyAttempts) => {
            let _ = player.kick(rt.locale.text("login.status.too-many-attempts", &[]));
            Ok(0)
        }
        Err(AuthGateError::AlreadyAuthenticated) => {
            inv.reply(&rt.locale.text("login.status.already-authenticated", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::BruteForceCooldown) => {
            inv.reply(&rt.locale.text("login.status.cooldown", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::AccountNotFound(_)) => {
            inv.reply(&rt.locale.text("login.status.not-registered", &[]))?;
            Ok(0)
        }
        Err(e) => {
            soulshale_plugin::warn!("authgate: login error for {username}: {e}");
            inv.reply(&render_text(&format!("<red>Authentication error: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_register(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&rt.locale.text("general.players-only", &[]))?;
        return Ok(0);
    };
    let player = Player::new(raw_uuid);
    let uuid = std_uuid(raw_uuid);
    let raw_args = inv.string("args").unwrap_or("");
    let mut parts = raw_args.split_whitespace();
    let Some(password) = parts.next() else {
        inv.reply(&rt.locale.text("register.reminder.chat", &[]))?;
        return Ok(0);
    };
    let confirm = parts.next();

    let state = plugin.sessions().get(uuid);
    let username = state
        .as_ref()
        .map(|s| s.username.clone())
        .or_else(|| player.name().ok())
        .unwrap_or_else(|| uuid.hyphenated().to_string());
    let ip = state
        .as_ref()
        .map(|s| s.ip.clone())
        .unwrap_or_else(|| "unknown".to_owned());

    match execute_register(
        plugin.storage(),
        plugin.sessions(),
        &rt.config,
        uuid,
        &username,
        &ip,
        password,
        confirm,
        now_epoch_ms(),
    ) {
        Ok(RegisterOutcome::Success { ip_limit_warning }) => {
            let empty = Text::plain("");
            let _ = player.title(&empty, &empty, 0, 1, 0);
            let _ = player.action_bar(Text::plain(""));
            if ip_limit_warning {
                inv.reply(&rt.locale.text("register.error.ip-limit", &[]))?;
            }
            inv.reply(&rt.locale.text("register.status.success", &[]))?;
            Ok(1)
        }
        Ok(RegisterOutcome::KickIpLimit) => {
            let _ = player.kick(rt.locale.text("register.error.ip-limit", &[]));
            Ok(0)
        }
        Err(AuthGateError::AlreadyAuthenticated) => {
            inv.reply(&rt.locale.text("login.status.already-authenticated", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::AccountAlreadyExists(_)) => {
            inv.reply(&rt.locale.text("register.status.already-registered", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordsDoNotMatch) => {
            inv.reply(&rt.locale.text("register.status.passwords-dont-match", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooShort { min }) => {
            let m = min.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-short", &[("min", &m)]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooLong { max }) => {
            let m = max.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-long", &[("max", &m)]))?;
            Ok(0)
        }
        Err(e) => {
            soulshale_plugin::warn!("authgate: register error for {username}: {e}");
            inv.reply(&render_text(&format!("<red>Registration error: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_changepassword(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let Sender::Player(raw_uuid) = inv.sender() else {
        inv.reply(&rt.locale.text("general.players-only", &[]))?;
        return Ok(0);
    };
    let uuid = std_uuid(raw_uuid);
    let raw_args = inv.string("args").unwrap_or("");
    let parts: Vec<&str> = raw_args.split_whitespace().collect();
    if parts.len() < 3 {
        inv.reply(&rt.locale.text("changepassword.usage", &[]))?;
        return Ok(0);
    }

    match execute_change_password(
        plugin.storage(),
        plugin.sessions(),
        &rt.config,
        uuid,
        parts[0],
        parts[1],
        parts[2],
    ) {
        Ok(()) => {
            inv.reply(&rt.locale.text("changepassword.success", &[]))?;
            Ok(1)
        }
        Err(AuthGateError::NotAuthenticated) => {
            inv.reply(&rt.locale.text("general.not-authenticated", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::InvalidPassword) => {
            inv.reply(&rt.locale.text("changepassword.wrong-old", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordsDoNotMatch) => {
            inv.reply(&rt.locale.text("register.status.passwords-dont-match", &[]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooShort { min }) => {
            let m = min.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-short", &[("min", &m)]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooLong { max }) => {
            let m = max.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-long", &[("max", &m)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Password change failed: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_accounts(
    plugin: &AuthGate,
    inv: &Invocation<'_>,
    target_opt: Option<&str>,
) -> Result<i32> {
    let rt = plugin.runtime();
    let ip_to_query = match (inv.sender(), target_opt) {
        (Sender::Player(raw_uuid), None) => {
            let uuid = std_uuid(raw_uuid);
            if !plugin.sessions().is_authenticated(uuid) {
                inv.reply(&rt.locale.text("general.not-authenticated", &[]))?;
                return Ok(0);
            }
            if let Some(state) = plugin.sessions().get(uuid)
                && state.ip != "unknown"
            {
                state.ip
            } else if let Ok(Some(acc)) = plugin.storage().get_by_uuid(uuid) {
                acc.last_login_ip
                    .or(acc.registration_ip)
                    .unwrap_or_else(|| "unknown".to_owned())
            } else {
                "unknown".to_owned()
            }
        }
        (Sender::Player(raw_uuid), Some(target)) => {
            let uuid = std_uuid(raw_uuid);
            if !plugin.sessions().is_authenticated(uuid) {
                inv.reply(&rt.locale.text("general.not-authenticated", &[]))?;
                return Ok(0);
            }
            let player = Player::new(raw_uuid);
            let self_name = player.name().unwrap_or_default();
            let is_self = self_name.eq_ignore_ascii_case(target);
            if !is_self && !player.has_permission(PERM_ADMIN).unwrap_or(false) {
                inv.reply(&rt.locale.text("general.no-permission", &[]))?;
                return Ok(0);
            }
            match plugin.storage().get_by_username(target) {
                Ok(Some(acc)) => acc
                    .last_login_ip
                    .or(acc.registration_ip)
                    .unwrap_or_else(|| "unknown".to_owned()),
                Ok(None) => {
                    inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
                    return Ok(0);
                }
                Err(e) => {
                    inv.reply(&render_text(&format!("<red>Database error: {e}</red>")))?;
                    return Ok(0);
                }
            }
        }
        (_, None) => {
            inv.reply(&render_text("<yellow>Usage: /accounts <player></yellow>"))?;
            return Ok(0);
        }
        (_, Some(target)) => match plugin.storage().get_by_username(target) {
            Ok(Some(acc)) => acc
                .last_login_ip
                .or(acc.registration_ip)
                .unwrap_or_else(|| "unknown".to_owned()),
            Ok(None) => {
                inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
                return Ok(0);
            }
            Err(e) => {
                inv.reply(&render_text(&format!("<red>Database error: {e}</red>")))?;
                return Ok(0);
            }
        },
    };

    match query_accounts_for_ip(plugin.storage(), &ip_to_query) {
        Ok(entries) if entries.is_empty() => {
            inv.reply(&rt.locale.text("accounts.none", &[("ip", &ip_to_query)]))?;
            Ok(1)
        }
        Ok(entries) => {
            let names = entries
                .iter()
                .map(|e| e.username.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let count = entries.len().to_string();
            inv.reply(&rt.locale.text(
                "accounts.header",
                &[("ip", &ip_to_query), ("count", &count), ("accounts", &names)],
            ))?;
            Ok(1)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Database error: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_admin_overview(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let total = plugin.storage().account_count().unwrap_or(0);
    let online_auth = plugin.sessions().authenticated_count();
    let msg = format!(
        "<gold><bold>AuthGate</bold></gold> <gray>(SparkLogin 1:1)</gray> <white>v{}</white>\n\
         <gray>DB:</gray> <yellow>{}</yellow> | <gray>Hash:</gray> <green>{}</green> | <gray>Accounts:</gray> <aqua>{}</aqua> | <gray>Authed Online:</gray> <aqua>{}</aqua>\n\
         <gray>Commands:</gray> <yellow>/sparklogin <reload|unregister|resetpassword|info|migrate></yellow>",
        env!("CARGO_PKG_VERSION"),
        rt.db_path.display(),
        rt.config.hash_algorithm().db_label(),
        total,
        online_auth,
    );
    inv.reply(&render_text(&msg))?;
    Ok(1)
}

fn handle_admin_reload(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let fresh = plugin.reload_runtime();
    if let Some(ref warn) = fresh.load_warning {
        inv.reply(&render_text(&format!("<yellow>Warning: {warn}</yellow>")))?;
    }
    inv.reply(&fresh.locale.text("general.reload-success", &[]))?;
    Ok(1)
}

fn handle_admin_unregister(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let target = inv.string("user").unwrap_or("").trim();
    if target.is_empty() {
        inv.reply(&render_text("<yellow>Usage: /sparklogin unregister <user></yellow>"))?;
        return Ok(0);
    }

    match plugin.storage().unregister_by_username(target) {
        Ok(Some(removed)) => {
            if let Ok(parsed_uuid) = StdUuid::parse_str(&removed.uuid) {
                let kick_msg = rt.locale.text("admin.unregistered-kicked", &[]);
                for pending in plugin.sessions().take_pending_configure_by_uuid(parsed_uuid) {
                    let _ = crate::dialog::send_config_disconnect(pending.connection, &kick_msg);
                    let _ = soulshale_plugin::raw::network::release_configuration(pending.connection);
                }
            }
            if let Some(online_uuid) = plugin.sessions().find_online_uuid_by_name(&removed.username) {
                plugin.sessions().remove(online_uuid);
                let _ = Player::new(abi_uuid(online_uuid))
                    .kick(rt.locale.text("admin.unregistered-kicked", &[]));
            }
            inv.reply(
                &rt.locale
                    .text("admin.unregister-success", &[("target", &removed.username)]),
            )?;
            Ok(1)
        }
        Ok(None) => {
            inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Unregister failed: {e}</red>")))?;
            Ok(0)
        }
    }
}

/// 1:1 SparkLogin `/sparklogin resetpassword <user>` — clears password and sets `requires_registration = 1`,
/// so the player sees the "Account Reset Detected" pre-join dialog on reconnect.
fn handle_admin_resetpassword_flag(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let target = inv.string("user").unwrap_or("").trim();
    if target.is_empty() {
        inv.reply(&render_text(
            "<yellow>Usage: /sparklogin resetpassword <user> [newpass]</yellow>",
        ))?;
        return Ok(0);
    }

    match plugin.storage().reset_account_for_reregistration(target) {
        Ok(Some(account)) => {
            let kick_msg = rt.locale.text("admin.resetpassword-kicked", &[]);
            if let Ok(parsed_uuid) = StdUuid::parse_str(&account.uuid) {
                for pending in plugin.sessions().take_pending_configure_by_uuid(parsed_uuid) {
                    let _ = crate::dialog::send_config_disconnect(pending.connection, &kick_msg);
                    let _ = soulshale_plugin::raw::network::release_configuration(pending.connection);
                }
            }
            if let Some(online_uuid) = plugin.sessions().find_online_uuid_by_name(&account.username) {
                plugin.sessions().remove(online_uuid);
                let _ = Player::new(abi_uuid(online_uuid)).kick(kick_msg);
            }
            inv.reply(
                &rt.locale
                    .text("admin.resetpassword-flag-success", &[("target", &account.username)]),
            )?;
            Ok(1)
        }
        Ok(None) => {
            inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Reset password failed: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_admin_resetpassword(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let target = inv.string("user").unwrap_or("").trim();
    let new_pass = inv.string("newpass").unwrap_or("").trim();
    if target.is_empty() || new_pass.is_empty() {
        inv.reply(&render_text(
            "<yellow>Usage: /sparklogin resetpassword <user> <newpass></yellow>",
        ))?;
        return Ok(0);
    }

    match execute_admin_reset_password(plugin.storage(), &rt.config, target, new_pass) {
        Ok((account, algo)) => {
            if let Some(online_uuid) = plugin.sessions().find_online_uuid_by_name(&account.username) {
                let ip = plugin
                    .sessions()
                    .get(online_uuid)
                    .map_or_else(|| "unknown".to_owned(), |s| s.ip);
                plugin.sessions().mark_unauthenticated(
                    online_uuid,
                    account.username.clone(),
                    ip,
                    true,
                    false,
                    now_epoch_ms(),
                );
                let player = Player::new(abi_uuid(online_uuid));
                let _ = player.send(rt.locale.text("admin.resetpassword-kicked", &[]));
                send_auth_prompt(
                    player,
                    &rt.locale,
                    &account.username,
                    true,
                    false,
                    rt.config.security.login_timeout_seconds,
                );
            }
            inv.reply(&rt.locale.text(
                "admin.resetpassword-success",
                &[("target", &account.username), ("algorithm", algo)],
            ))?;
            Ok(1)
        }
        Err(AuthGateError::AccountNotFound(_)) => {
            inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooShort { min }) => {
            let m = min.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-short", &[("min", &m)]))?;
            Ok(0)
        }
        Err(AuthGateError::PasswordTooLong { max }) => {
            let m = max.to_string();
            inv.reply(&rt.locale.text("register.status.password-too-long", &[("max", &m)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Reset password failed: {e}</red>")))?;
            Ok(0)
        }
    }
}

fn handle_admin_info(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let target = inv.string("user").unwrap_or("").trim();
    if target.is_empty() {
        inv.reply(&render_text("<yellow>Usage: /sparklogin info <user></yellow>"))?;
        return Ok(0);
    }

    match plugin.storage().get_by_username(target) {
        Ok(Some(acc)) => {
            let online_authed = StdUuid::parse_str(&acc.uuid)
                .ok()
                .is_some_and(|id| plugin.sessions().is_authenticated(id));
            let info = format_account_info(&acc, online_authed);
            inv.reply(&render_text(&info))?;
            Ok(1)
        }
        Ok(None) => {
            inv.reply(&rt.locale.text("admin.account-not-found", &[("target", target)]))?;
            Ok(0)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Database error: {e}</red>")))?;
            Ok(0)
        }
    }
}

/// Formats account metadata for `/sparklogin info <user>`.
pub fn format_account_info(acc: &AccountRecord, online_authed: bool) -> String {
    let reg_at = format_epoch_ms(acc.registered_at);
    let last_login = format_epoch_ms(acc.last_login);
    let reg_ip = acc.registration_ip.as_deref().unwrap_or("unknown");
    let last_ip = acc.last_login_ip.as_deref().unwrap_or("unknown");
    let has_session = acc.session_token.is_some();
    format!(
        "<gold><bold>Account Info: {}</bold></gold>\n\
         <gray>UUID:</gray> <white>{}</white>\n\
         <gray>Hash Type:</gray> <aqua>{}</aqua> | <gray>Needs Reset:</gray> <white>{}</white>\n\
         <gray>Registered:</gray> <white>{}</white> <gray>(IP: {})</gray>\n\
         <gray>Last Login:</gray> <white>{}</white> <gray>(IP: {})</gray>\n\
         <gray>Session Active:</gray> <white>{}</white> | <gray>Online Authenticated:</gray> <white>{}</white>",
        acc.username,
        acc.uuid,
        acc.hash_type,
        acc.requires_registration,
        reg_at,
        reg_ip,
        last_login,
        last_ip,
        has_session,
        online_authed,
    )
}

fn handle_admin_migrate(plugin: &AuthGate, inv: &Invocation<'_>) -> Result<i32> {
    let rt = plugin.runtime();
    let candidate: PathBuf = rt.sparklogin_dir.join(&rt.config.database.file);
    match plugin.storage().migrate_from_external(&candidate) {
        Ok(report) => {
            let msg = if report.already_same_db {
                format!(
                    "<green>AuthGate is already using SparkLogin database directly ({}) with zero-copy parity. \
                     Total: {} (BCrypt: {}, Argon2id: {}).</green>",
                    report.source_path.display(),
                    report.total_accounts,
                    report.bcrypt_accounts,
                    report.argon2_accounts,
                )
            } else {
                format!(
                    "<green>Migration complete from {}. Imported {} accounts and {} IP records. \
                     Total: {} (BCrypt: {}, Argon2id: {}).</green>",
                    report.source_path.display(),
                    report.accounts_imported,
                    report.ip_entries_imported,
                    report.total_accounts,
                    report.bcrypt_accounts,
                    report.argon2_accounts,
                )
            };
            inv.reply(&render_text(&msg))?;
            Ok(1)
        }
        Err(e) => {
            inv.reply(&render_text(&format!("<red>Migration failed: {e}</red>")))?;
            Ok(0)
        }
    }
}
