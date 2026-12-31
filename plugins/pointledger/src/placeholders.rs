//! Registers both `playerpoints` and `pointsapi` placeholder namespaces at `ServicePriority::Highest`.
//!
//! Supported placeholders (for both `playerpoints_*` and `pointsapi_*`):
//! - `points`
//! - `points_formatted`
//! - `points_shorthand`
//! - `leaderboard_position`
//! - `leaderboard_<n>`
//! - `leaderboard_<n>_name`
//! - `leaderboard_<n>_amount`
//! - `leaderboard_<n>_amount_formatted`
//! - `leaderboard_<n>_amount_shorthand`

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::Result;
use soulshale_plugin::abi::Uuid as AbiUuid;
use soulshale_plugin::services::{self, ServicePriority};
use uuid::Uuid;

use crate::locale::LocaleRegistry;
use crate::storage::PointsStorage;

/// Placeholder namespaces registered by `pointledger` (`pointledger` canonical + legacy aliases).
pub const NAMESPACES: [&str; 3] = ["pointledger", "playerpoints", "pointsapi"];

/// Shared runtime snapshot for placeholder resolution.
#[derive(Debug)]
pub struct PlaceholderState {
    pub storage: Arc<PointsStorage>,
    pub locale: RwLock<Arc<LocaleRegistry>>,
}

/// Registers both `playerpoints` and `pointsapi` placeholder namespaces with `Highest` priority.
pub fn register(state: Arc<PlaceholderState>) -> Result<()> {
    for ns in NAMESPACES {
        let st = Arc::clone(&state);
        services::register_placeholders(ns, ServicePriority::Highest, move |player, params| {
            let locale = Arc::clone(&st.locale.read());
            let uuid = player.map(|p| Uuid::from_bytes(uuid_to_bytes(p)));
            resolve(&st.storage, &locale, uuid, params)
        })?;
    }
    Ok(())
}

/// Unregisters both placeholder namespaces cleanly during disable.
pub fn unregister() {
    for ns in NAMESPACES {
        let _ = services::unregister_placeholders(ns);
    }
}

/// Resolves a single `playerpoints` / `pointsapi` placeholder parameter string.
pub fn resolve(
    storage: &PointsStorage,
    locale: &LocaleRegistry,
    player: Option<Uuid>,
    params: &str,
) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    match key.as_str() {
        "points" => {
            let balance = player
                .and_then(|u| storage.get_points(u).ok())
                .unwrap_or(0);
            Some(balance.to_string())
        }
        "points_formatted" => {
            let balance = player
                .and_then(|u| storage.get_points(u).ok())
                .unwrap_or(0);
            Some(locale.format_points(balance))
        }
        "points_shorthand" => {
            let balance = player
                .and_then(|u| storage.get_points(u).ok())
                .unwrap_or(0);
            Some(locale.format_shorthand(balance))
        }
        "leaderboard_position" => {
            let pos = player
                .and_then(|u| storage.leaderboard_position(u).ok().flatten())
                .unwrap_or(0);
            Some(pos.to_string())
        }
        _ => resolve_leaderboard_param(storage, locale, &key),
    }
}

fn resolve_leaderboard_param(
    storage: &PointsStorage,
    locale: &LocaleRegistry,
    key: &str,
) -> Option<String> {
    let rest = key.strip_prefix("leaderboard_")?;
    let (rank_str, suffix) = match rest.find('_') {
        Some(idx) => (&rest[..idx], Some(&rest[idx + 1..])),
        None => (rest, None),
    };
    let rank: usize = rank_str.parse().ok()?;
    if rank == 0 {
        return None;
    }

    let entry = storage.leaderboard_rank(rank).ok().flatten();
    match suffix {
        None => Some(match entry {
            Some(e) => format!("{} - {}", e.username, locale.format_points(e.points)),
            None => locale.leaderboard_empty_entry(),
        }),
        Some("name") => Some(match entry {
            Some(e) => e.username,
            None => locale.leaderboard_empty_entry(),
        }),
        Some("amount") => Some(entry.map_or_else(|| "0".to_owned(), |e| e.points.to_string())),
        Some("amount_formatted") => Some(
            entry.map_or_else(|| "0".to_owned(), |e| locale.format_points(e.points)),
        ),
        Some("amount_shorthand") => Some(
            entry.map_or_else(|| "0".to_owned(), |e| locale.format_shorthand(e.points)),
        ),
        Some(_) => None,
    }
}

/// Convenience helper converting an ABI UUID directly for tests/callers.
pub fn abi_uuid_to_uuid(raw: AbiUuid) -> Uuid {
    Uuid::from_bytes(uuid_to_bytes(raw))
}
