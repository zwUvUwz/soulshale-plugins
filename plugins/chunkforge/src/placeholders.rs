//! PlaceholderAPI-compatible `chunky` namespace registered on `soulshale.services`.

use std::sync::Arc;

use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::Result;

use crate::engine::SharedState;
use crate::storage::TaskLifecycle;

/// Registers the `%chunkforge_*%` placeholder namespace on `soulshale.services`.
pub fn register(state: Arc<SharedState>) -> Result<()> {
    services::register_placeholders("chunkforge", ServicePriority::Normal, move |_player, params| {
        resolve_placeholder(&state, params)
    })
}

/// Resolves a `chunky` placeholder parameter string.
///
/// Supported placeholders:
/// - `%chunky_pregeneration_running_<world>%`
/// - `%chunky_pregeneration_percent_<world>%`
/// - `%chunky_pregeneration_rate_<world>%`
/// - `%chunky_pregeneration_eta_<world>%`
/// - `%chunky_pregeneration_chunks_<world>%`
/// - `%chunky_pregeneration_total_<world>%`
/// - `%chunky_pregeneration_state_<world>%`
pub fn resolve_placeholder(state: &SharedState, params: &str) -> Option<String> {
    let trimmed = params.trim();
    let rest = trimmed.strip_prefix("pregeneration_")?;

    let (metric, world) = if let Some(w) = rest.strip_prefix("running_") {
        ("running", w)
    } else if rest == "running" {
        ("running", "")
    } else if let Some(w) = rest.strip_prefix("percent_") {
        ("percent", w)
    } else if rest == "percent" {
        ("percent", "")
    } else if let Some(w) = rest.strip_prefix("rate_") {
        ("rate", w)
    } else if rest == "rate" {
        ("rate", "")
    } else if let Some(w) = rest.strip_prefix("eta_") {
        ("eta", w)
    } else if rest == "eta" {
        ("eta", "")
    } else if let Some(w) = rest.strip_prefix("chunks_") {
        ("chunks", w)
    } else if rest == "chunks" {
        ("chunks", "")
    } else if let Some(w) = rest.strip_prefix("total_") {
        ("total", w)
    } else if rest == "total" {
        ("total", "")
    } else if let Some(w) = rest.strip_prefix("state_") {
        ("state", w)
    } else if rest == "state" {
        ("state", "")
    } else {
        return None;
    };

    let tasks = state.tasks.read();
    let target_world = if world.is_empty() {
        tasks
            .values()
            .find(|t| t.record.state == TaskLifecycle::Running)
            .map(|t| t.record.world.clone())
            .unwrap_or_else(|| state.selection.read().world.clone())
    } else {
        world.to_owned()
    };

    let task = tasks.iter().find(|(k, _)| k.eq_ignore_ascii_case(&target_world)).map(|(_, v)| v);
    let value = match (metric, task) {
        ("running", Some(t)) => (t.record.state == TaskLifecycle::Running).to_string(),
        ("running", None) => "false".to_owned(),
        ("percent", Some(t)) => format!("{:.2}", t.record.percent()),
        ("percent", None) => "0.00".to_owned(),
        ("rate", Some(t)) => format!("{:.1}", t.record.rate_cps),
        ("rate", None) => "0.0".to_owned(),
        ("eta", Some(t)) => SharedState::format_eta(t.record.eta_secs()),
        ("eta", None) => "--:--:--".to_owned(),
        ("chunks", Some(t)) => t.record.processed.to_string(),
        ("chunks", None) => "0".to_owned(),
        ("total", Some(t)) => t.record.total.to_string(),
        ("total", None) => "0".to_owned(),
        ("state", Some(t)) => t.record.state.as_str().to_owned(),
        ("state", None) => "idle".to_owned(),
        _ => return None,
    };
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patterns::{Pattern, Selection};
    use crate::shapes::Shape;

    #[test]
    fn placeholder_namespace_resolves_all_metrics() {
        let dir = std::env::temp_dir().join(format!("chunkforge_papi_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = SharedState::new(dir.clone());

        assert_eq!(resolve_placeholder(&state, "pregeneration_running_world").as_deref(), Some("false"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_percent_world").as_deref(), Some("0.00"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_eta_world").as_deref(), Some("--:--:--"));

        let sel = Selection {
            world: "world".to_owned(),
            shape: Shape::Square,
            pattern: Pattern::Loop,
            center_x: 0.0,
            center_z: 0.0,
            radius_x: 32.0,
            radius_z: 32.0,
            csv_path: None,
        };
        state.start_task(sel).expect("start");
        if let Some(t) = state.tasks.write().get_mut("world") {
            t.record.total = 100;
            t.record.processed = 25;
            t.record.rate_cps = 5.0;
        }

        assert_eq!(resolve_placeholder(&state, "pregeneration_running_world").as_deref(), Some("true"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_percent_world").as_deref(), Some("25.00"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_rate_world").as_deref(), Some("5.0"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_eta_world").as_deref(), Some("00:00:15"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_chunks_world").as_deref(), Some("25"));
        assert_eq!(resolve_placeholder(&state, "pregeneration_total_world").as_deref(), Some("100"));
        assert_eq!(resolve_placeholder(&state, "unknown_metric"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
