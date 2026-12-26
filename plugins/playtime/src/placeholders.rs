//! `%playtime_*%` placeholder registration at `ServicePriority::Highest`.
//!
//! Supported placeholders:
//! - `%playtime_time%` / `%playtime_playtime%`
//! - `%playtime_active%` / `%playtime_afk%`
//! - `%playtime_session%` / `%playtime_daily%`
//! - `%playtime_hours%`, `%playtime_days%`, `%playtime_minutes%`, `%playtime_seconds%`
//! - `%playtime_times_joined%` / `%playtime_joins%`
//! - `%playtime_date_joined%`
//! - `%playtime_streak%`
//! - `%playtime_top_<N>_name%` / `%playtime_top_<N>_time%` / `%playtime_top_<N>_seconds%`

use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use parking_lot::RwLock;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::Result;
use uuid::Uuid;

use crate::config::LoadedBundle;
use crate::storage::{PlayTimeStorage, PlayerSnapshot};
use crate::text::{format_duration, format_join_date};

/// Registered placeholder namespace.
pub const NAMESPACE: &str = "playtime";

/// Shared state for the `%playtime_*%` placeholder resolver.
#[derive(Debug)]
pub struct PlaceholderState {
    /// Hot-reloadable config bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Playtime storage engine.
    pub storage: Arc<PlayTimeStorage>,
}

/// Registers `%playtime_*%` at `ServicePriority::Highest`.
pub fn register(state: Arc<PlaceholderState>) -> Result<()> {
    services::register_placeholders(NAMESPACE, ServicePriority::Highest, move |player, params| {
        let bundle = Arc::clone(&state.bundle.read());
        let snap = player.and_then(|p| {
            let uuid = Uuid::from_bytes(uuid_to_bytes(p));
            state.storage.snapshot(uuid)
        });
        resolve_placeholder(&bundle, &state.storage, snap.as_ref(), params)
    })
}

/// Unregisters the `playtime` placeholder namespace on disable.
pub fn unregister() {
    let _ = services::unregister_placeholders(NAMESPACE);
}

/// Pure resolver used by both live Soulshale callbacks and unit tests.
#[must_use]
pub fn resolve_placeholder(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    snap: Option<&PlayerSnapshot>,
    params: &str,
) -> Option<String> {
    let key = params.trim().to_ascii_lowercase();
    let settings = &bundle.config.settings;
    let no_data = &bundle.config.placeholders_no_data;

    // Leaderboard placeholders work even without a player context.
    if let Some(rest) = key.strip_prefix("top_") {
        return resolve_top_placeholder(bundle, storage, rest, no_data);
    }

    let s = snap?;
    let val = match key.as_str() {
        "time" | "playtime" => format_duration(s.total_seconds, settings),
        "active" | "active_playtime" => format_duration(s.active_seconds(), settings),
        "afk" | "afk_time" => format_duration(s.afk_seconds, settings),
        "session" => format_duration(s.session_seconds, settings),
        "daily" => format_duration(s.daily_seconds, settings),
        "hours" => (s.total_seconds / 3_600).to_string(),
        "days" => (s.total_seconds / 86_400).to_string(),
        "minutes" => (s.total_seconds / 60).to_string(),
        "seconds" => s.total_seconds.to_string(),
        "times_joined" | "joins" => s.joins.to_string(),
        "date_joined" | "first_joined" => format_join_date(s.first_join_ms, &settings.join_date_format),
        "streak" | "streaks" => s.max_streak_days.to_string(),
        _ => return None,
    };
    Some(val)
}

fn resolve_top_placeholder(
    bundle: &LoadedBundle,
    storage: &PlayTimeStorage,
    rest: &str,
    no_data: &str,
) -> Option<String> {
    let (rank_str, field) = rest.split_once('_')?;
    let rank: usize = rank_str.parse().ok()?;
    if rank == 0 {
        return Some(no_data.to_owned());
    }
    let top = storage.top_overall(rank);
    let entry = top.get(rank - 1);
    let out = match field {
        "name" => entry.map_or_else(|| no_data.to_owned(), |e| e.name.clone()),
        "time" | "playtime" => entry.map_or_else(
            || no_data.to_owned(),
            |e| format_duration(e.seconds, &bundle.config.settings),
        ),
        "seconds" => entry.map_or_else(|| no_data.to_owned(), |e| e.seconds.to_string()),
        _ => return None,
    };
    Some(out)
}
