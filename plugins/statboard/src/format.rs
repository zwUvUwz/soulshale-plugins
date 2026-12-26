//! Text formatting matching `PlayerStats.jar` 1:1 (summary, detail views, help, top).

use std::collections::HashMap;

use crate::model::{PlayerStatisticsSnapshot, TopEntry};

/// Canonical detail option metadata matching `PlayerStatsCommand.DETAIL_OPTIONS`.
#[derive(Clone, Copy, Debug)]
pub struct DetailOption {
    /// Primary key (e.g. `blocks_broken`).
    pub key: &'static str,
    /// Display label.
    pub label: &'static str,
    /// Short description shown in `/pshelp`.
    pub description: &'static str,
    /// Accepted aliases.
    pub aliases: &'static [&'static str],
}

/// All supported detail keys matching `PlayerStats.jar`.
pub const DETAIL_OPTIONS: &[DetailOption] = &[
    DetailOption {
        key: "movement",
        label: "Movement",
        description: "Walking, sprinting, and sneaking distances.",
        aliases: &["move"],
    },
    DetailOption {
        key: "blocks_broken",
        label: "Blocks Broken",
        description: "Per-material block destruction counts.",
        aliases: &["blocks_destroyed", "broken"],
    },
    DetailOption {
        key: "blocks_placed",
        label: "Blocks Placed",
        description: "Per-material block placement counts.",
        aliases: &["placed"],
    },
    DetailOption {
        key: "interactions",
        label: "Interactions",
        description: "Items and blocks interacted with most.",
        aliases: &["interact"],
    },
    DetailOption {
        key: "combat",
        label: "Combat",
        description: "Deaths, joins, and favorite mob targets.",
        aliases: &["kills", "mobs"],
    },
    DetailOption {
        key: "crafting",
        label: "Crafting",
        description: "Most frequently crafted items.",
        aliases: &["crafted"],
    },
    DetailOption {
        key: "drops",
        label: "Drops",
        description: "Items the player drops most often.",
        aliases: &["dropped"],
    },
    DetailOption {
        key: "pickups",
        label: "Pickups",
        description: "Items the player collects most often.",
        aliases: &["picked_up", "collected"],
    },
    DetailOption {
        key: "playtime",
        label: "Playtime",
        description: "Total recorded playtime for the player.",
        aliases: &["time"],
    },
    DetailOption {
        key: "totals",
        label: "Totals",
        description: "Overall counters such as jumps and block totals.",
        aliases: &["total", "summary"],
    },
];

/// Resolves a detail key or alias to its canonical key.
pub fn resolve_detail_key(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    for opt in DETAIL_OPTIONS {
        if opt.key == lower || opt.aliases.contains(&lower.as_str()) {
            return Some(opt.key);
        }
    }
    None
}

/// Formats a distance value in blocks (`%,.1f blocks`).
pub fn format_distance(dist: f64) -> String {
    format!("{dist:.1} blocks")
}

/// Formats an integer with comma thousands separators (`%,d`).
pub fn format_count(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats a duration in seconds as `%dh %02dm %02ds`, `%dm %02ds`, or `%ds`.
pub fn format_duration(total_secs: i64) -> String {
    let secs = total_secs.max(0);
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let rem = secs % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m {rem:02}s")
    } else if mins > 0 {
        format!("{mins}m {rem:02}s")
    } else {
        format!("{rem}s")
    }
}

/// Prettifies a material or entity key (e.g. `GRASS_BLOCK` -> `Grass Block`).
pub fn prettify_key(raw: &str) -> String {
    let cleaned = raw
        .strip_prefix("block:")
        .or_else(|| raw.strip_prefix("item:"))
        .unwrap_or(raw);
    cleaned
        .split(['_', ' '])
        .filter(|s| !s.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_uppercase().to_string();
                    s.push_str(&chars.as_str().to_ascii_lowercase());
                    s
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns top `limit` entries sorted descending by count, then alphabetically.
pub fn top_entries(map: &HashMap<String, i64>, limit: usize) -> Vec<(String, i64)> {
    let mut pairs: Vec<(String, i64)> = map.iter().map(|(k, &v)| (k.clone(), v)).collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs.truncate(limit);
    pairs
}

/// Builds the legacy-colored summary message matching `PlayerStatsCommand.buildSummaryComponent`.
pub fn format_summary(snap: &PlayerStatisticsSnapshot, top_limit: usize) -> String {
    let mut lines = Vec::new();
    lines.push(format!("&6PlayerStats » &e{}", snap.name));
    lines.push(format!(
        "&7Walk: &f{} &8• &7Sprint: &f{} &8• &7Sneak: &f{}",
        format_distance(snap.walk_distance),
        format_distance(snap.sprint_distance),
        format_distance(snap.sneak_distance),
    ));
    lines.push(format!(
        "&7Jumps: &f{} &8• &7Blocks Broken: &f{} &8• &7Blocks Placed: &f{}",
        format_count(snap.jump_count),
        format_count(snap.blocks_broken),
        format_count(snap.blocks_placed),
    ));
    lines.push(format!(
        "&7Deaths: &f{} &8• &7Entity Kills: &f{} &8• &7Joins: &f{}",
        format_count(snap.death_count),
        format_count(snap.total_entity_kills()),
        format_count(snap.join_count),
    ));
    lines.push(format!(
        "&7Playtime: &f{}",
        format_duration(snap.play_time_secs())
    ));

    append_top_section(&mut lines, "Top Blocks Destroyed", &snap.broken_blocks, top_limit);
    append_top_section(&mut lines, "Top Blocks Placed", &snap.placed_blocks, top_limit);
    append_top_section(&mut lines, "Top Interactions", &snap.interactions, top_limit);
    append_top_section(&mut lines, "Top Entity Kills", &snap.entity_kills, top_limit);
    append_top_section(&mut lines, "Top Crafted Items", &snap.crafted_items, top_limit);
    append_top_section(&mut lines, "Top Dropped Items", &snap.dropped_items, top_limit);
    append_top_section(&mut lines, "Top Picked Up Items", &snap.picked_up_items, top_limit);

    let keys = DETAIL_OPTIONS
        .iter()
        .map(|o| o.key)
        .collect::<Vec<_>>()
        .join(" | ");
    lines.push(format!("&7Details: &e{keys}"));
    lines.join("\n")
}

/// Builds a detailed category message matching `PlayerStatsCommand.buildDetailComponent`.
pub fn format_detail(
    snap: &PlayerStatisticsSnapshot,
    detail_key: &str,
    detail_limit: usize,
) -> String {
    let mut lines = Vec::new();
    match detail_key {
        "movement" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Movement", snap.name));
            lines.push(format!("&7Walked: &f{}", format_distance(snap.walk_distance)));
            lines.push(format!("&7Sprinted: &f{}", format_distance(snap.sprint_distance)));
            lines.push(format!("&7Sneaked: &f{}", format_distance(snap.sneak_distance)));
            lines.push(format!("&7Total: &f{}", format_distance(snap.total_distance())));
            lines.push(format!("&7Jumps: &f{}", format_count(snap.jump_count)));
        }
        "blocks_broken" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Blocks Broken", snap.name));
            lines.push(format!("&7Blocks Broken: &f{}", format_count(snap.blocks_broken)));
            append_top_section(&mut lines, "Top Blocks Destroyed", &snap.broken_blocks, detail_limit);
        }
        "blocks_placed" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Blocks Placed", snap.name));
            lines.push(format!("&7Blocks Placed: &f{}", format_count(snap.blocks_placed)));
            append_top_section(&mut lines, "Top Blocks Placed", &snap.placed_blocks, detail_limit);
        }
        "interactions" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Interactions", snap.name));
            lines.push(format!(
                "&7Interactions Tracked: &f{}",
                format_count(snap.total_interactions())
            ));
            append_top_section(&mut lines, "Top Interactions", &snap.interactions, detail_limit);
        }
        "combat" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Combat", snap.name));
            lines.push(format!("&7Deaths: &f{}", format_count(snap.death_count)));
            lines.push(format!("&7Joins: &f{}", format_count(snap.join_count)));
            lines.push(format!(
                "&7Entity Kills: &f{}",
                format_count(snap.total_entity_kills())
            ));
            append_top_section(&mut lines, "Top Entity Kills", &snap.entity_kills, detail_limit);
        }
        "crafting" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Crafting", snap.name));
            lines.push(format!(
                "&7Total Crafted: &f{}",
                format_count(snap.total_crafted())
            ));
            append_top_section(&mut lines, "Top Crafted Items", &snap.crafted_items, detail_limit);
        }
        "drops" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Drops", snap.name));
            lines.push(format!(
                "&7Total Dropped: &f{}",
                format_count(snap.total_dropped())
            ));
            append_top_section(&mut lines, "Top Dropped Items", &snap.dropped_items, detail_limit);
        }
        "pickups" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Pickups", snap.name));
            lines.push(format!(
                "&7Total Picked Up: &f{}",
                format_count(snap.total_picked_up())
            ));
            append_top_section(
                &mut lines,
                "Top Picked Up Items",
                &snap.picked_up_items,
                detail_limit,
            );
        }
        "playtime" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Playtime", snap.name));
            lines.push(format!(
                "&7Total Playtime: &f{}",
                format_duration(snap.play_time_secs())
            ));
        }
        "totals" => {
            lines.push(format!("&6PlayerStats » &e{} &7— Totals", snap.name));
            lines.push(format!("&7Jumps: &f{}", format_count(snap.jump_count)));
            lines.push(format!("&7Blocks Broken: &f{}", format_count(snap.blocks_broken)));
            lines.push(format!("&7Blocks Placed: &f{}", format_count(snap.blocks_placed)));
            lines.push(format!("&7Items Crafted: &f{}", format_count(snap.total_crafted())));
            lines.push(format!("&7Items Dropped: &f{}", format_count(snap.total_dropped())));
            lines.push(format!(
                "&7Items Picked Up: &f{}",
                format_count(snap.total_picked_up())
            ));
            lines.push(format!(
                "&7Interactions Tracked: &f{}",
                format_count(snap.total_interactions())
            ));
            lines.push(format!(
                "&7Entity Kills: &f{}",
                format_count(snap.total_entity_kills())
            ));
            lines.push(format!("&7Deaths: &f{}", format_count(snap.death_count)));
            lines.push(format!("&7Joins: &f{}", format_count(snap.join_count)));
            lines.push(format!(
                "&7Total Playtime: &f{}",
                format_duration(snap.play_time_secs())
            ));
        }
        _ => return format_summary(snap, detail_limit),
    }
    lines.join("\n")
}

/// Builds the `/ps top [metric]` leaderboard message.
pub fn format_top(metric: &str, entries: &[TopEntry]) -> String {
    let mut lines = Vec::new();
    let label = prettify_key(metric);
    lines.push(format!("&6PlayerStats » &eTop {label}"));
    if entries.is_empty() {
        lines.push("&7No statistics recorded yet.".to_owned());
        return lines.join("\n");
    }
    for (idx, entry) in entries.iter().enumerate() {
        let val = match metric.to_ascii_lowercase().as_str() {
            "playtime" | "time" => format_duration((entry.value / 1000.0) as i64),
            "walk" | "walk_distance" | "sprint" | "sprint_distance" | "sneak"
            | "sneak_distance" | "distance" | "movement" => format_distance(entry.value),
            _ => format_count(entry.value as i64),
        };
        lines.push(format!("&e#{} &f{} &7— &a{}", idx + 1, entry.name, val));
    }
    lines.join("\n")
}

/// Builds `/playerstatshelp` matching `PlayerStatsHelpCommand`.
pub fn format_help() -> String {
    let keys = DETAIL_OPTIONS
        .iter()
        .map(|o| o.key)
        .collect::<Vec<_>>()
        .join(", ");
    [
        "&6PlayerStats » Help".to_owned(),
        "&eCommands:".to_owned(),
        "&7• &f/playerstats &7— Shows your own statistics. &8(Permission: playerstats.view.self)".to_owned(),
        "&7• &f/playerstats <player> [detail|gui|top|reload|status] &7— Shows another player's stats with optional details. &8(Permission: playerstats.view.other)".to_owned(),
        String::new(),
        format!("&eAvailable detail keys: &f{keys}"),
        String::new(),
        "&ePermissions:".to_owned(),
        "&7• &fplayerstats.view.self &7— View your own stats (default: allowed).".to_owned(),
        "&7• &fplayerstats.view.other &7— View other players' stats (default: OP).".to_owned(),
        "&7• &fplayerstats.admin &7— Admin commands (reload, status) (default: OP).".to_owned(),
    ]
    .join("\n")
}

fn append_top_section(
    lines: &mut Vec<String>,
    title: &str,
    map: &HashMap<String, i64>,
    limit: usize,
) {
    let items = top_entries(map, limit);
    if items.is_empty() {
        return;
    }
    lines.push(format!("&6{title}:"));
    for (key, count) in items {
        lines.push(format!("&7  • &f{}: &a{}", prettify_key(&key), format_count(count)));
    }
}
