//! `%esgui_*%` placeholder registration at `ServicePriority::Highest`.
//!
//! Supported placeholders:
//! - `%esgui_shop_sections%` — count of enabled shop sections
//! - `%esgui_shop_items%` — total count of shop items

use std::sync::Arc;

use parking_lot::RwLock;
use soulshale_plugin::Result;
use soulshale_plugin::services::{self, ServicePriority};

use crate::config::ShopBundle;

/// Canonical registered placeholder namespace.
pub const NAMESPACE: &str = "shopgui";
/// All placeholder namespaces (`shopgui` canonical + `esgui` legacy alias).
pub const NAMESPACES: [&str; 2] = ["shopgui", "esgui"];

/// Registers `%shopgui_*%` and `%esgui_*%` placeholders.
pub fn register(bundle: Arc<RwLock<Arc<ShopBundle>>>) -> Result<()> {
    for ns in NAMESPACES {
        let b = Arc::clone(&bundle);
        services::register_placeholders(ns, ServicePriority::Highest, move |_player, params| {
            let snap = Arc::clone(&b.read());
            resolve_placeholder(&snap, params)
        })?;
    }
    Ok(())
}

/// Unregisters all `shopgui` placeholder namespaces cleanly on disable.
pub fn unregister() {
    for ns in NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
}

/// Pure placeholder resolution helper for unit testing.
#[must_use]
pub fn resolve_placeholder(bundle: &ShopBundle, params: &str) -> Option<String> {
    match params.trim().to_ascii_lowercase().as_str() {
        "shop_sections" => Some(
            bundle
                .sections
                .values()
                .filter(|s| s.enable)
                .count()
                .to_string(),
        ),
        "shop_items" => Some(bundle.total_items.to_string()),
        _ => None,
    }
}
