//! Core permissions, color resolution, and `%chatcolor_*%` placeholder registration.

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::{Result, raw};
use uuid::Uuid;

use crate::chatcolor::color::{
    ColorSpec, color_to_hex, extract_modifiers, format_modifiers_code, parse_color_expression,
};
use crate::chatcolor::config::LoadedBundle;
use crate::chatcolor::storage::{PlayerColorData, PlayerStore};

/// Placeholder namespace registered with Soulshale (`%chatcolor_*%`).
pub const NAMESPACE: &str = "chatcolor";

/// Abstraction over permission checks for deterministic unit testing.
pub trait PermissionChecker: Send + Sync {
    /// Returns `true` when the player holds `node`.
    fn has_permission(&self, node: &str) -> bool;
}

/// Live permission checker backed by `raw::commands::has_permission`.
#[derive(Clone, Copy, Debug)]
pub struct HostPermissionChecker {
    player: AbiUuid,
}

impl HostPermissionChecker {
    /// Creates a live checker for `player`.
    #[must_use]
    pub const fn new(player: AbiUuid) -> Self {
        Self { player }
    }
}

impl PermissionChecker for HostPermissionChecker {
    fn has_permission(&self, node: &str) -> bool {
        raw::commands::has_permission(self.player, node).unwrap_or(false)
    }
}

/// Checks whether a player has permission for a standard color code (`0`..`f`).
#[must_use]
pub fn has_color_perm(perms: &dyn PermissionChecker, code: char) -> bool {
    let lower = code.to_ascii_lowercase();
    perms.has_permission("adminsuite.chatcolor.admin")
        || perms.has_permission("adminsuite.chatcolor.color.*")
        || perms.has_permission(&format!("adminsuite.chatcolor.color.{lower}"))
}

/// Checks whether a player has permission for a formatting modifier (`k`..`o`).
#[must_use]
pub fn has_modifier_perm(perms: &dyn PermissionChecker, code: char) -> bool {
    let lower = code.to_ascii_lowercase();
    perms.has_permission("adminsuite.chatcolor.admin")
        || perms.has_permission("adminsuite.chatcolor.modifier.*")
        || perms.has_permission(&format!("adminsuite.chatcolor.modifier.{lower}"))
}

/// Checks whether a player has permission for hex/gradient/pattern chat colors.
#[must_use]
pub fn has_hex_perm(perms: &dyn PermissionChecker) -> bool {
    perms.has_permission("adminsuite.chatcolor.admin")
        || perms.has_permission("adminsuite.chatcolor.color.*")
        || perms.has_permission("adminsuite.chatcolor.hex")
}

/// Checks whether a player has permission for a custom color name.
#[must_use]
pub fn has_custom_color_perm(perms: &dyn PermissionChecker, name: &str) -> bool {
    let key = name.trim().trim_start_matches('%');
    perms.has_permission("adminsuite.chatcolor.admin")
        || perms.has_permission("adminsuite.chatcolor.custom.*")
        || perms.has_permission(&format!("adminsuite.chatcolor.custom.{key}"))
}

/// Resolves the effective raw color string for a player, honoring `groups.yml`
/// (when `force-group-colors` is enabled), custom colors (`%name`), and defaults.
#[must_use]
pub fn resolve_effective_color_raw(
    bundle: &LoadedBundle,
    data: &PlayerColorData,
    perms: &dyn PermissionChecker,
) -> String {
    if bundle.config.settings.force_group_colors {
        for (group_name, group_color) in &bundle.groups {
            if perms.has_permission(&format!("adminsuite.chatcolor.group.{group_name}")) {
                return resolve_custom_ref(bundle, group_color);
            }
        }
    }

    let raw = data.color.trim();
    if raw.is_empty() {
        return if bundle.config.settings.default_color_enabled {
            bundle.config.settings.default_color.clone()
        } else {
            "&f".to_owned()
        };
    }
    resolve_custom_ref(bundle, raw)
}

/// If `raw` starts with `%`, resolves it against `custom-colors.yml`.
#[must_use]
pub fn resolve_custom_ref(bundle: &LoadedBundle, raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(name) = trimmed.strip_prefix('%')
        && let Some((_, val)) = bundle.get_custom_color(name)
    {
        return val.to_owned();
    }
    trimmed.to_owned()
}

/// Shared state backing `%chatcolor_*%` placeholders.
#[derive(Debug)]
pub struct PlaceholderState {
    /// Hot-reloadable config bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent player store.
    pub store: Arc<PlayerStore>,
}

/// Registers `%chatcolor_*%` placeholders at `ServicePriority::Normal`.
pub fn register(state: Arc<PlaceholderState>) -> Result<()> {
    services::register_placeholders(NAMESPACE, ServicePriority::Normal, move |player, params| {
        let bundle = Arc::clone(&state.bundle.read());
        let Some(abi_uuid) = player else {
            return resolve_placeholder_no_player(&bundle, params);
        };
        let uuid = Uuid::from_bytes(uuid_to_bytes(abi_uuid));
        let data = state.store.get(uuid);
        let perms = HostPermissionChecker::new(abi_uuid);
        resolve_placeholder(&bundle, &data, &perms, params)
    })
}

/// Unregisters `%chatcolor_*%` placeholders cleanly on disable.
pub fn unregister() {
    let _ = services::unregister_placeholders(NAMESPACE);
}

/// Player-independent fallback values for `%chatcolor_*%`.
#[must_use]
pub fn resolve_placeholder_no_player(bundle: &LoadedBundle, params: &str) -> Option<String> {
    let def = &bundle.config.settings.default_color;
    match params.trim().to_ascii_lowercase().as_str() {
        "color" | "full_color" => Some(def.clone()),
        "modifiers" => Some(String::new()),
        "hex" => Some(color_to_hex(def)),
        _ => None,
    }
}

/// Pure resolver for `%chatcolor_color%`, `%chatcolor_full_color%`, `%chatcolor_modifiers%`,
/// and `%chatcolor_hex%`.
#[must_use]
pub fn resolve_placeholder(
    bundle: &LoadedBundle,
    data: &PlayerColorData,
    perms: &dyn PermissionChecker,
    params: &str,
) -> Option<String> {
    let effective = resolve_effective_color_raw(bundle, data, perms);
    match params.trim().to_ascii_lowercase().as_str() {
        "color" => {
            if let Some((spec, _)) = parse_color_expression(&effective) {
                let base = match spec {
                    ColorSpec::Legacy(c) => format!("&{c}"),
                    ColorSpec::Hex(rgb) => rgb.to_legacy_hex(),
                    ColorSpec::Gradient(_) | ColorSpec::Pattern(_) => effective,
                };
                Some(base)
            } else {
                Some(effective)
            }
        }
        "full_color" => Some(effective),
        "modifiers" => {
            let mods = extract_modifiers(&effective);
            Some(format_modifiers_code(&mods))
        }
        "hex" => Some(color_to_hex(&effective)),
        _ => None,
    }
}
