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

/// Registered placeholder namespace.
pub const NAMESPACE: &str = "esgui";

/// Registers `%esgui_*%` placeholders.
pub fn register(bundle: Arc<RwLock<Arc<ShopBundle>>>) -> Result<()> {
    services::register_placeholders(NAMESPACE, ServicePriority::Highest, move |_player, params| {
        let snap = Arc::clone(&bundle.read());
        resolve_placeholder(&snap, params)
    })
}

/// Unregisters `%esgui_*%` placeholders cleanly on disable.
pub fn unregister() {
    let _ = services::unregister_placeholders(NAMESPACE);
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
