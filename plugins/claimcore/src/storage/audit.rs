//! Audit log formatting and query helpers (`ClaimLog` synthesis).

use crate::model::ClaimLogEntry;

/// Formats a single [`ClaimLogEntry`] as a concise MiniMessage line.
pub fn format_log_entry(entry: &ClaimLogEntry) -> String {
    let ts = chrono::DateTime::from_timestamp_millis(entry.created_at)
        .map(|dt| dt.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "unknown".to_owned());
    let detail = if entry.detail.is_empty() {
        String::new()
    } else {
        format!(" <dark_gray>-</dark_gray> <gray>{}</gray>", entry.detail)
    };
    format!(
        "<dark_gray>[{ts}]</dark_gray> <gold>#{}</gold> <aqua>{}</aqua> <yellow>{}</yellow> <gray>({} {},{},{}){}</gray>",
        entry.claim_id,
        entry.actor_name,
        entry.action,
        entry.world,
        entry.x,
        entry.y,
        entry.z,
        detail
    )
}
