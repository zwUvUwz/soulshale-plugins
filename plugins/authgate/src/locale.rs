//! Localization loader for `SparkLogin/lang/*.yml` with MiniMessage & legacy rendering.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_yaml::Value as YamlValue;
use soulshale_plugin::Text;

/// Built-in default English messages matching `SparkLogin/lang/en_US.yml` plus command/prompt defaults.
const DEFAULT_MESSAGES: &[(&str, &str)] = &[
    ("login.dialog.title", "<gold><bold>SparkLogin - Verification Required</bold></gold>"),
    (
        "login.dialog.body",
        "<white>Welcome back, <yellow>{player}</yellow>!\nPlease enter your password to authenticate and join the world.</white>",
    ),
    ("login.dialog.password-label", "<yellow>Enter Password</yellow>"),
    ("login.dialog.submit-button", "<green>Login</green>"),
    ("login.dialog.cancel-button", "<red>Quit</red>"),
    ("login.dialog.subtitle", "<yellow>Use /login <password> to authenticate</yellow>"),
    ("login.status.success", "<green>Successfully authenticated. Welcome to the server!</green>"),
    (
        "login.status.incorrect-password",
        "<red>Incorrect password! Please try again ({attempts}/{max_attempts}).</red>",
    ),
    (
        "login.status.too-many-attempts",
        "<red>Too many incorrect login attempts! Please reconnect.</red>",
    ),
    (
        "login.status.already-authenticated",
        "<yellow>You are already authenticated.</yellow>",
    ),
    (
        "login.status.not-registered",
        "<red>You do not have an account yet. Please use <yellow>/register <password> <confirm></yellow>.</red>",
    ),
    (
        "login.status.cooldown",
        "<red>Please wait a moment before trying to log in again.</red>",
    ),
    (
        "login.status.timeout",
        "<red>Authentication timed out! Please reconnect and log in within {seconds}s.</red>",
    ),
    (
        "login.reminder.actionbar",
        "<gold>Authenticate: <yellow>/login <password></yellow> <gray>({seconds}s left)</gray></gold>",
    ),
    (
        "login.reminder.chat",
        "<gold>Please authenticate using <yellow>/login <password></yellow>.</gold>",
    ),
    ("register.dialog.title", "<gold><bold>SparkLogin - Account Creation</bold></gold>"),
    (
        "register.dialog.body",
        "<white>Welcome <yellow>{player}</yellow>!\nYou do not have an account registered yet.\nPlease secure your profile by creating a password below.</white>",
    ),
    (
        "register.dialog.password-label",
        "<yellow>Choose a Password ({min}-{max} characters)</yellow>",
    ),
    ("register.dialog.confirm-label", "<yellow>Confirm Password</yellow>"),
    ("register.dialog.submit-button", "<green>Register</green>"),
    ("register.dialog.cancel-button", "<red>Quit</red>"),
    (
        "register.dialog.subtitle",
        "<yellow>Use /register <password> <confirm></yellow>",
    ),
    (
        "register.status.success",
        "<green>Registration complete! Your profile is safe. Enjoy your play!</green>",
    ),
    (
        "register.status.already-registered",
        "<red>Your account is already registered. Please use <yellow>/login <password></yellow>.</red>",
    ),
    (
        "register.status.password-too-short",
        "<red>Your password is too short! Minimum length is {min} characters.</red>",
    ),
    (
        "register.status.password-too-long",
        "<red>Your password is too long! Maximum length is {max} characters.</red>",
    ),
    (
        "register.status.passwords-dont-match",
        "<red>Passwords do not match! Please verify your spelling.</red>",
    ),
    (
        "register.error.ip-limit",
        "<red>Too many accounts are registered from your IP address. Registration is disabled for this IP.</red>",
    ),
    (
        "register.reminder.actionbar",
        "<gold>Register: <yellow>/register <password> <confirm></yellow> <gray>({seconds}s left)</gray></gold>",
    ),
    (
        "register.reminder.chat",
        "<gold>Please create an account using <yellow>/register <password> <confirm></yellow>.</gold>",
    ),
    ("reset.dialog.title", "<gold><bold>⚠ Account Reset Detected</bold></gold>"),
    (
        "reset.dialog.body",
        "<white>An administrator reset your account.\nYour previous password is no longer valid.\nYou must create a new password before joining the server.</white>",
    ),
    ("reset.dialog.continue-button", "<green>Continue</green>"),
    (
        "session.restored",
        "<green>Your login session was restored automatically. Welcome back!</green>",
    ),
    ("general.canceled", "<red>Authentication process canceled. Connection terminated.</red>"),
    (
        "general.no-permission",
        "<red>You do not have permission to execute this command.</red>",
    ),
    (
        "general.reload-success",
        "<green>Configuration and localization properties successfully reloaded!</green>",
    ),
    (
        "general.not-authenticated",
        "<red>You must authenticate first! Use <yellow>/login <password></yellow> or <yellow>/register <password> <confirm></yellow>.</red>",
    ),
    (
        "general.command-blocked",
        "<red>You cannot use that command before authenticating. Use <yellow>/login</yellow> or <yellow>/register</yellow>.</red>",
    ),
    (
        "general.players-only",
        "<red>Only online players can use this command.</red>",
    ),
    (
        "changepassword.usage",
        "<yellow>Usage: /changepassword <oldPassword> <newPassword> <confirmPassword></yellow>",
    ),
    (
        "changepassword.success",
        "<green>Your password has been updated successfully!</green>",
    ),
    (
        "changepassword.wrong-old",
        "<red>Your current password is incorrect.</red>",
    ),
    (
        "accounts.header",
        "<gold>Accounts registered on IP <yellow>{ip}</yellow> ({count}): <white>{accounts}</white></gold>",
    ),
    (
        "accounts.none",
        "<yellow>No accounts found for IP <white>{ip}</white>.</yellow>",
    ),
    (
        "admin.account-not-found",
        "<red>No account found for player <yellow>{target}</yellow>.</red>",
    ),
    (
        "admin.unregister-success",
        "<green>Unregistered account <yellow>{target}</yellow> successfully.</green>",
    ),
    (
        "admin.resetpassword-success",
        "<green>Reset password for <yellow>{target}</yellow> successfully (algorithm: {algorithm}).</green>",
    ),
    (
        "admin.resetpassword-flag-success",
        "<green>Reset account <yellow>{target}</yellow>. Player must create a new password via dialog on reconnect.</green>",
    ),
    (
        "admin.resetpassword-kicked",
        "<yellow>Your password was reset by an administrator. Please log in with your new password.</yellow>",
    ),
    (
        "admin.unregistered-kicked",
        "<red>Your account was unregistered by an administrator. Please reconnect to register again.</red>",
    ),
    (
        "dialog.error.db-connect",
        "A database connection error occurred. Please try reconnecting.",
    ),
    (
        "dialog.error.too-many-pending",
        "Too many players are currently logging in. Please retry shortly.",
    ),
    (
        "dialog.error.server-busy",
        "<red>Server is busy authenticating. Please try again.</red>",
    ),
    (
        "dialog.error.empty-login-password",
        "<red>Password input cannot be empty.</red>",
    ),
    (
        "dialog.error.empty-register-password",
        "<red>Password must not be blank.</red>",
    ),
    (
        "dialog.error.login-data-failed",
        "Data loading failed. Try connecting again.",
    ),
    (
        "dialog.error.register-internal",
        "Registration failed due to internal error. Try again.",
    ),
    (
        "dialog.error.register-db-failed",
        "Registration failed due to database load issues. Try again.",
    ),
    (
        "general.shutdown-reload",
        "Server is performing a reload or restarting. Please reconnect shortly.",
    ),
];

/// Flattened dot-key localization registry.
#[derive(Clone, Debug)]
pub struct LocaleRegistry {
    language: String,
    source_path: Option<PathBuf>,
    messages: BTreeMap<String, String>,
}

impl LocaleRegistry {
    /// Loads `<language>.yml` from `primary_dir/lang`, then `fallback_dir/lang`, falling back to `en_US.yml` and built-ins.
    pub fn load(primary_dir: &Path, fallback_dir: &Path, language: &str) -> Self {
        let mut messages: BTreeMap<String, String> = DEFAULT_MESSAGES
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();

        let lang = if language.trim().is_empty() {
            "en_US"
        } else {
            language.trim()
        };

        let candidates = [
            primary_dir.join("lang").join(format!("{lang}.yml")),
            primary_dir.join("lang").join("en_US.yml"),
            fallback_dir.join("lang").join(format!("{lang}.yml")),
            fallback_dir.join("lang").join("en_US.yml"),
        ];

        let mut source_path = None;
        for path in candidates {
            if path.is_file()
                && let Ok(raw) = fs::read_to_string(&path)
                && let Ok(yaml) = serde_yaml::from_str::<YamlValue>(&raw)
            {
                flatten_yaml("", &yaml, &mut messages);
                source_path = Some(path);
                break;
            }
        }

        Self {
            language: lang.to_owned(),
            source_path,
            messages,
        }
    }

    /// Loads messages directly from a YAML string overlaid on built-in defaults (useful in tests).
    pub fn from_yaml_str(language: &str, raw: &str) -> Result<Self, serde_yaml::Error> {
        let mut messages: BTreeMap<String, String> = DEFAULT_MESSAGES
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let yaml: YamlValue = serde_yaml::from_str(raw)?;
        flatten_yaml("", &yaml, &mut messages);
        Ok(Self {
            language: language.to_owned(),
            source_path: None,
            messages,
        })
    }

    /// Active language code.
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Disk file loaded for this locale, if any.
    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// Returns raw template string for `key`.
    pub fn raw<'a>(&'a self, key: &'a str) -> &'a str {
        self.messages.get(key).map(String::as_str).unwrap_or(key)
    }

    /// Substitutes `{placeholder}` pairs in template `key` and returns the formatted string.
    pub fn format(&self, key: &str, vars: &[(&str, &str)]) -> String {
        let mut out = self.raw(key).to_owned();
        for (k, v) in vars {
            let needle = format!("{{{k}}}");
            out = out.replace(&needle, v);
        }
        out
    }

    /// Renders template `key` with `{placeholder}` substitutions as a Soulshale [`Text`].
    pub fn text(&self, key: &str, vars: &[(&str, &str)]) -> Text {
        render_text(&self.format(key, vars))
    }
}

/// Renders MiniMessage or legacy `&` formatted text cleanly into [`Text`].
pub fn render_text(input: &str) -> Text {
    if input.contains('<') && input.contains('>') {
        Text::mini(input)
    } else if input.contains('&') {
        Text::legacy(input)
    } else if input.contains('§') {
        Text::legacy_section(input)
    } else {
        Text::plain(input)
    }
}

fn flatten_yaml(prefix: &str, value: &YamlValue, out: &mut BTreeMap<String, String>) {
    match value {
        YamlValue::Mapping(map) => {
            for (k, v) in map {
                if let Some(key_str) = k.as_str() {
                    let next = if prefix.is_empty() {
                        key_str.to_owned()
                    } else {
                        format!("{prefix}.{key_str}")
                    };
                    flatten_yaml(&next, v, out);
                }
            }
        }
        YamlValue::String(s) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), s.clone());
        }
        YamlValue::Number(n) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), n.to_string());
        }
        YamlValue::Bool(b) if !prefix.is_empty() => {
            out.insert(prefix.to_owned(), b.to_string());
        }
        _ => {}
    }
}
