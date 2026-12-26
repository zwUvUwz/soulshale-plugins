//! Registers `%alonsotags_*%` placeholders at `ServicePriority::Highest` so `tablistpro`,
//! `nametagdisplay`, chat plugins, and scoreboards display player tags seamlessly.
//!
//! Supported placeholders:
//! - `%alonsotags_tag%`
//! - `%alonsotags_tag_chat%`
//! - `%alonsotags_tag_tab%`
//! - `%alonsotags_tag_scoreboard%`
//! - `%alonsotags_tag_raw%`
//! - `%alonsotags_tag_name%`
//! - `%alonsotags_tag_id%` / `%alonsotags_tag_identifier%`
//! - `%alonsotags_tag_description%`
//! - `%alonsotags_recognition_title%` (+ `_chat`, `_name_tag`, `_scoreboard`)
//! - `%alonsotags_color%` / `%alonsotags_color_id%`
//! - `%alonsotags_unlocked%` / `%alonsotags_total%`
//! - `%alonsotags_has_tag%`
//! - `%alonsotags_has_<id>%`

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::{Result, raw};
use uuid::Uuid;

use crate::config::{ColorDef, LoadedBundle, PermissionMode, TagDef};
use crate::storage::{PlayerTagData, TagStorage};
use crate::text::{apply_tag_color, strip_color_codes};

/// Registered placeholder namespace.
pub const NAMESPACE: &str = "alonsotags";

/// Abstraction over permission checks so unit tests can evaluate tag ownership without a live host.
pub trait PermissionChecker: Send + Sync {
    /// Returns `true` when the player holds `node`.
    fn has_permission(&self, node: &str) -> bool;
}

/// Live permission checker backed by Soulshale's `raw::commands::has_permission`.
#[derive(Clone, Copy, Debug)]
pub struct HostPermissionChecker {
    player: AbiUuid,
}

impl HostPermissionChecker {
    /// Creates a checker for `player`.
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

/// Shared state backing the `%alonsotags_*%` placeholder closure.
#[derive(Debug)]
pub struct PlaceholderState {
    /// Hot-reloadable config/tags/colors bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent player tag storage.
    pub storage: Arc<TagStorage>,
}

/// Registers the `alonsotags` placeholder namespace at `ServicePriority::Highest`.
pub fn register(state: Arc<PlaceholderState>) -> Result<()> {
    services::register_placeholders(NAMESPACE, ServicePriority::Highest, move |player, params| {
        let bundle = Arc::clone(&state.bundle.read());
        let Some(abi_uuid) = player else {
            return resolve_placeholder_no_player(&bundle, params);
        };
        let uuid = Uuid::from_bytes(uuid_to_bytes(abi_uuid));
        let data = state.storage.get_cached(uuid);
        let perms = HostPermissionChecker::new(abi_uuid);
        let mut val = resolve_placeholder(&bundle, &data, &perms, params)?;
        if bundle.config.parse_output && matches!(params.trim(), "tag" | "tag_chat" | "tag_tab" | "tag_scoreboard")
            && val.contains('%')
            && let Ok(parsed) = services::resolve_placeholders(Some(abi_uuid), &val)
        {
            val = parsed;
        }
        Some(val)
    })
}

/// Unregisters the `alonsotags` placeholder namespace cleanly on disable.
pub fn unregister() {
    let _ = services::unregister_placeholders(NAMESPACE);
}

/// Checks whether `player` has unlocked `tag` (either free, purchased in DB, or holds permission).
#[must_use]
pub fn player_has_tag(tag: &TagDef, data: &PlayerTagData, perms: &dyn PermissionChecker) -> bool {
    if tag.is_free_for_all() {
        return true;
    }
    if data.has_purchased(&tag.id) {
        return true;
    }
    if tag.is_purchasable() && tag.has_no_permission_requirement() {
        // Purchasable with Permission: "none" requires purchasing it first.
        return false;
    }
    check_permission_spec(&tag.permission, tag.permission_type, &tag.permissions, perms)
}

/// Checks whether `player` has permission to use `color`.
#[must_use]
pub fn player_has_color(color: &ColorDef, perms: &dyn PermissionChecker) -> bool {
    if color.is_free() {
        return true;
    }
    check_permission_spec(
        &color.permission,
        color.permission_type,
        &color.permissions,
        perms,
    )
}

/// Checks a permission requirement (`Permission` + `Permission-type` + `Permissions`).
#[must_use]
pub fn check_permission_spec(
    single: &str,
    mode: PermissionMode,
    list: &[String],
    perms: &dyn PermissionChecker,
) -> bool {
    match mode {
        PermissionMode::None => {
            let trimmed = single.trim();
            trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("none")
                || perms.has_permission(trimmed)
        }
        PermissionMode::RequireAll => list
            .iter()
            .filter(|p| !p.trim().is_empty() && !p.trim().eq_ignore_ascii_case("none"))
            .all(|p| perms.has_permission(p.trim())),
        PermissionMode::RequireOne => {
            let active: Vec<&str> = list
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("none"))
                .collect();
            active.is_empty() || active.iter().any(|p| perms.has_permission(p))
        }
    }
}

/// Computes the rendered active tag string (with `{COLOR}` substituted) for a player, or `None`.
#[must_use]
pub fn render_active_tag(bundle: &LoadedBundle, data: &PlayerTagData) -> Option<String> {
    if !data.has_active_tag() {
        return None;
    }
    if data.is_using_custom_tag() {
        return Some(data.custom_tag.clone());
    }
    let tag = bundle.get_tag(&data.selected_tag)?;
    let color = bundle.resolve_color_code(tag, &data.selected_color);
    Some(apply_tag_color(&tag.tag, &color))
}

/// Computes the rendered active tag displayname for a player, or `None`.
#[must_use]
pub fn render_active_tag_name(bundle: &LoadedBundle, data: &PlayerTagData) -> Option<String> {
    if !data.has_active_tag() {
        return None;
    }
    if data.is_using_custom_tag() {
        return Some(data.custom_tag.clone());
    }
    let tag = bundle.get_tag(&data.selected_tag)?;
    let color = bundle.resolve_color_code(tag, &data.selected_color);
    Some(apply_tag_color(&tag.displayname, &color))
}

/// Computes the rendered recognition title for a player, or `None`.
#[must_use]
pub fn render_active_recognition_title(
    bundle: &LoadedBundle,
    data: &PlayerTagData,
) -> Option<String> {
    if !data.has_active_tag() {
        return None;
    }
    if data.is_using_custom_tag() {
        let t = data.custom_recognition_title.trim();
        return (!t.is_empty()).then(|| t.to_owned());
    }
    let tag = bundle.get_tag(&data.selected_tag)?;
    if tag.recognition_title.trim().is_empty() {
        return None;
    }
    let color = bundle.resolve_color_code(tag, &data.selected_color);
    Some(apply_tag_color(&tag.recognition_title, &color))
}

/// Computes the active color code string for a player.
#[must_use]
pub fn resolve_active_color_code(bundle: &LoadedBundle, data: &PlayerTagData) -> String {
    if let Some(tag) = bundle.get_tag(&data.selected_tag) {
        return bundle.resolve_color_code(tag, &data.selected_color);
    }
    if let Some(color) = bundle.get_color(&data.selected_color)
        && !color.color.eq_ignore_ascii_case("none")
    {
        return color.color.clone();
    }
    String::new()
}

/// Resolves player-independent placeholders (e.g. `%alonsotags_total%`).
#[must_use]
pub fn resolve_placeholder_no_player(bundle: &LoadedBundle, params: &str) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    match key.as_str() {
        "total" => Some(bundle.tags.len().to_string()),
        "unlocked" => Some("0".to_owned()),
        "has_tag" => Some("false".to_owned()),
        "tag" => Some(bundle.config.messages.placeholders.tag.none.clone()),
        "tag_chat" => Some(bundle.config.messages.placeholders.tag_chat.none.clone()),
        "tag_tab" => Some(bundle.config.messages.placeholders.tag_tab.none.clone()),
        "tag_scoreboard" => Some(
            bundle
                .config
                .messages
                .placeholders
                .tag_scoreboard
                .none
                .clone(),
        ),
        "tag_raw" | "tag_name" | "color" => Some(String::new()),
        "tag_id" | "tag_identifier" => Some(
            bundle
                .config
                .messages
                .placeholders
                .tag_identifier
                .none
                .clone(),
        ),
        _ => None,
    }
}

/// Pure resolver for all `%alonsotags_*%` placeholders.
#[must_use]
pub fn resolve_placeholder(
    bundle: &LoadedBundle,
    data: &PlayerTagData,
    perms: &dyn PermissionChecker,
    params: &str,
) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    let ph = &bundle.config.messages.placeholders;
    let rendered_tag = render_active_tag(bundle, data);

    match key.as_str() {
        "tag" => Some(match &rendered_tag {
            Some(t) => ph.tag.format.replace("{TAG}", t),
            None => ph.tag.none.clone(),
        }),
        "tag_chat" => Some(match &rendered_tag {
            Some(t) => ph.tag_chat.format.replace("{TAG}", t),
            None => ph.tag_chat.none.clone(),
        }),
        "tag_tab" => Some(match &rendered_tag {
            Some(t) => ph.tag_tab.format.replace("{TAG}", t),
            None => ph.tag_tab.none.clone(),
        }),
        "tag_scoreboard" => Some(match &rendered_tag {
            Some(t) => ph.tag_scoreboard.format.replace("{TAG}", t),
            None => ph.tag_scoreboard.none.clone(),
        }),
        "tag_raw" => Some(
            rendered_tag
                .as_deref()
                .map(strip_color_codes)
                .unwrap_or_default(),
        ),
        "tag_name" => Some(
            render_active_tag_name(bundle, data)
                .unwrap_or_else(|| ph.tag.none.clone()),
        ),
        "tag_id" | "tag_identifier" => Some(if rendered_tag.is_some() {
            ph.tag_identifier.format.replace("{TAG}", &data.selected_tag)
        } else {
            ph.tag_identifier.none.clone()
        }),
        "tag_description" => {
            let desc = bundle
                .get_tag(&data.selected_tag)
                .filter(|_| rendered_tag.is_some())
                .map(|t| t.description.join(" "))
                .filter(|d| !d.trim().is_empty());
            Some(match desc {
                Some(d) => ph.tag_description.format.replace("{DESCRIPTION}", &d),
                None => ph.tag_description.none.clone(),
            })
        }
        "recognition_title" => {
            let rt = render_active_recognition_title(bundle, data);
            Some(match rt {
                Some(t) => ph.recognition_title.format.replace("{RECOGNITION-TITLE}", &t),
                None => ph.recognition_title.none.clone(),
            })
        }
        "recognition_title_chat" => {
            let rt = render_active_recognition_title(bundle, data);
            Some(match rt {
                Some(t) => ph
                    .recognition_title_chat
                    .format
                    .replace("{RECOGNITION-TITLE}", &t),
                None => ph.recognition_title_chat.none.clone(),
            })
        }
        "recognition_title_name_tag" => {
            let rt = render_active_recognition_title(bundle, data);
            Some(match rt {
                Some(t) => ph
                    .recognition_title_name_tag
                    .format
                    .replace("{RECOGNITION-TITLE}", &t),
                None => ph.recognition_title_name_tag.none.clone(),
            })
        }
        "recognition_title_scoreboard" => {
            let rt = render_active_recognition_title(bundle, data);
            Some(match rt {
                Some(t) => ph
                    .recognition_title_scoreboard
                    .format
                    .replace("{RECOGNITION-TITLE}", &t),
                None => ph.recognition_title_scoreboard.none.clone(),
            })
        }
        "color" => Some(resolve_active_color_code(bundle, data)),
        "color_id" => Some(data.selected_color.clone()),
        "unlocked" => {
            let count = bundle
                .tags
                .iter()
                .filter(|t| player_has_tag(t, data, perms))
                .count();
            Some(count.to_string())
        }
        "total" => Some(bundle.tags.len().to_string()),
        "has_tag" => Some(if rendered_tag.is_some() {
            "true".to_owned()
        } else {
            "false".to_owned()
        }),
        _ => {
            if let Some(tag_id) = key.strip_prefix("has_") {
                let owns = bundle
                    .get_tag(tag_id)
                    .is_some_and(|tag| player_has_tag(tag, data, perms));
                return Some(if owns {
                    "true".to_owned()
                } else {
                    "false".to_owned()
                });
            }
            None
        }
    }
}
