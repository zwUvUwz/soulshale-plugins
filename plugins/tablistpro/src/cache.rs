//! Per-player diff cache (ensures zero redundant packets/FFI calls when rendered output is
//! unchanged) and nanosecond CPU telemetry for `/tab cpu`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use soulshale_plugin::bossbar::{BarColor, BarStyle};
use soulshale_plugin::scoreboard::{CollisionRule, TeamColor, Visibility};

/// Cached rendered state of a single player's team assignment & formatting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedTeamState {
    pub team_name: String,
    pub prefix_json: String,
    pub suffix_json: String,
    pub color: Option<TeamColor>,
    pub collision: CollisionRule,
    pub visibility: Visibility,
    pub see_invisibles: bool,
}

/// Cached rendered state of one bossbar shown to a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedBossBarState {
    pub text_json: String,
    pub progress_bits: u32,
    pub color: BarColor,
    pub style: BarStyle,
    pub visible: bool,
}

/// Cached rendered state of a player's sidebar scoreboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CachedScoreboardState {
    pub active_name: Option<String>,
    pub title_json: String,
    /// `(left_display_json, right_fixed_json)` per visible line (top to bottom).
    pub lines: Vec<(String, Option<String>)>,
}

/// Complete per-player diff cache. Every update checks equality before touching the Soulshale host.
#[derive(Clone, Debug, Default)]
pub struct PlayerRenderCache {
    pub header_raw: Option<String>,
    pub footer_raw: Option<String>,
    pub header_json: Option<String>,
    pub footer_json: Option<String>,
    pub list_name_raw: Option<String>,
    pub list_name_json: Option<String>,
    pub list_order: Option<i32>,
    pub team: Option<CachedTeamState>,
    pub scoreboard_title_raw: Option<String>,
    pub scoreboard_lines_raw: Vec<String>,
    pub scoreboard: CachedScoreboardState,
    pub bossbars: HashMap<String, CachedBossBarState>,
    /// Mirrored teams currently installed on this player's personal sidebar [`Board`].
    pub board_teams: HashMap<String, CachedTeamState>,
    /// Last `TabEngine::team_revision` synced onto this player's personal board.
    pub board_teams_rev: u64,
    /// Last synced `playerlist-objective` score per holder on this player's board.
    pub list_objective_active: bool,
    pub list_objective_scores: HashMap<String, (i32, String)>,
}

impl PlayerRenderCache {
    /// Updates cached header/footer; returns `true` ONLY if either changed.
    pub fn diff_header_footer(&mut self, header_json: &str, footer_json: &str) -> bool {
        if self.header_json.as_deref() == Some(header_json)
            && self.footer_json.as_deref() == Some(footer_json)
        {
            return false;
        }
        self.header_json = Some(header_json.to_owned());
        self.footer_json = Some(footer_json.to_owned());
        true
    }

    /// Updates cached player list name; returns `true` ONLY if changed.
    pub fn diff_list_name(&mut self, list_name_json: &str) -> bool {
        if self.list_name_json.as_deref() == Some(list_name_json) {
            return false;
        }
        self.list_name_json = Some(list_name_json.to_owned());
        true
    }

    /// Updates cached player list order; returns `true` ONLY if changed.
    pub fn diff_list_order(&mut self, order: i32) -> bool {
        if self.list_order == Some(order) {
            return false;
        }
        self.list_order = Some(order);
        true
    }

    /// Updates cached team state; returns `(changed, previous_team_name_if_renamed)`.
    pub fn diff_team(&mut self, next: &CachedTeamState) -> (bool, Option<String>) {
        if self.team.as_ref() == Some(next) {
            return (false, None);
        }
        let prev_name = self
            .team
            .as_ref()
            .filter(|old| old.team_name != next.team_name)
            .map(|old| old.team_name.clone());
        self.team = Some(next.clone());
        (true, prev_name)
    }

    /// Updates cached sidebar scoreboard; returns `true` ONLY if title, active board, or any line changed.
    pub fn diff_scoreboard(&mut self, next: &CachedScoreboardState) -> bool {
        if &self.scoreboard == next {
            return false;
        }
        self.scoreboard = next.clone();
        true
    }

    /// Updates cached bossbar state; returns `true` ONLY if text, progress, color, style, or visibility changed.
    pub fn diff_bossbar(&mut self, bar_name: &str, next: &CachedBossBarState) -> bool {
        if self.bossbars.get(bar_name) == Some(next) {
            return false;
        }
        self.bossbars.insert(bar_name.to_owned(), next.clone());
        true
    }
}

/// Lock-free nanosecond CPU accounting per subsystem for `/tab cpu`.
#[derive(Debug, Default)]
pub struct CpuMetrics {
    pub ticks: AtomicU64,
    pub total_ns: AtomicU64,
    pub snapshot_ns: AtomicU64,
    pub header_footer_ns: AtomicU64,
    pub tablist_names_ns: AtomicU64,
    pub teams_ns: AtomicU64,
    pub scoreboard_ns: AtomicU64,
    pub bossbar_ns: AtomicU64,
    pub packets_sent: AtomicU64,
    pub cache_hits: AtomicU64,
}

/// Point-in-time snapshot of [`CpuMetrics`] for display in `/tab cpu`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuSnapshot {
    pub ticks: u64,
    pub total_ms: f64,
    pub avg_tick_ms: f64,
    pub snapshot_ms: f64,
    pub header_footer_ms: f64,
    pub tablist_names_ms: f64,
    pub teams_ms: f64,
    pub scoreboard_ms: f64,
    pub bossbar_ms: f64,
    pub packets_sent: u64,
    pub cache_hits: u64,
}

impl CpuMetrics {
    /// Adds `ns` nanoseconds to an atomic counter.
    #[inline]
    pub fn add(counter: &AtomicU64, ns: u64) {
        counter.fetch_add(ns, Ordering::Relaxed);
    }

    /// Returns a formatted snapshot in milliseconds.
    pub fn snapshot(&self) -> CpuSnapshot {
        let ticks = self.ticks.load(Ordering::Relaxed);
        let to_ms = |ns: u64| ns as f64 / 1_000_000.0;
        let total_ns = self.total_ns.load(Ordering::Relaxed);
        let total_ms = to_ms(total_ns);
        let avg_tick_ms = if ticks > 0 {
            total_ms / ticks as f64
        } else {
            0.0
        };
        CpuSnapshot {
            ticks,
            total_ms,
            avg_tick_ms,
            snapshot_ms: to_ms(self.snapshot_ns.load(Ordering::Relaxed)),
            header_footer_ms: to_ms(self.header_footer_ns.load(Ordering::Relaxed)),
            tablist_names_ms: to_ms(self.tablist_names_ns.load(Ordering::Relaxed)),
            teams_ms: to_ms(self.teams_ns.load(Ordering::Relaxed)),
            scoreboard_ms: to_ms(self.scoreboard_ns.load(Ordering::Relaxed)),
            bossbar_ms: to_ms(self.bossbar_ns.load(Ordering::Relaxed)),
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            cache_hits: self.cache_hits.load(Ordering::Relaxed),
        }
    }

    /// Resets all counters (e.g. on `/tab reload`).
    pub fn reset(&self) {
        self.ticks.store(0, Ordering::Relaxed);
        self.total_ns.store(0, Ordering::Relaxed);
        self.snapshot_ns.store(0, Ordering::Relaxed);
        self.header_footer_ns.store(0, Ordering::Relaxed);
        self.tablist_names_ns.store(0, Ordering::Relaxed);
        self.teams_ns.store(0, Ordering::Relaxed);
        self.scoreboard_ns.store(0, Ordering::Relaxed);
        self.bossbar_ns.store(0, Ordering::Relaxed);
        self.packets_sent.store(0, Ordering::Relaxed);
        self.cache_hits.store(0, Ordering::Relaxed);
    }
}
