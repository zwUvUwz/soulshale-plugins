//! Thread-safe stop-drop-and-roll state machine and engine.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use parking_lot::RwLock;
use rand::Rng;
use soulshale_plugin::abi::Uuid;

use crate::config::{StopDropRollConfig, load_from_dir, resolve_config_dir};

/// Minimum remaining fire ticks before we snap straight to extinguished (`0`).
const EXTINGUISH_SNAP_TICKS: i64 = 1;

/// Per-player rolling window state.
#[derive(Debug, Clone)]
pub struct PlayerRollState {
    /// Peak observed fire ticks for the current burning episode.
    pub peak_fire_ticks: i64,
    /// Timestamps of sneak presses inside the current rolling window.
    pub sneak_times: Vec<Instant>,
    /// Last accepted roll timestamp for cooldown enforcement.
    pub last_roll_at: Option<Instant>,
}

impl PlayerRollState {
    fn new(fire_ticks: i64) -> Self {
        Self {
            peak_fire_ticks: fire_ticks.max(1),
            sneak_times: Vec::new(),
            last_roll_at: None,
        }
    }
}

/// Outcome of processing a single sneak press while a player is burning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollOutcome {
    /// Player is not burning (`fire_ticks <= 0`).
    NotBurning,
    /// Ignored because cooldown has not elapsed yet.
    Cooldown,
    /// Roll succeeded and fully extinguished the player.
    Extinguished {
        /// New fire ticks (`0`).
        new_fire_ticks: i64,
        /// Rendered actionbar text (`actionbar-success`).
        actionbar: String,
    },
    /// Roll succeeded and reduced remaining fire ticks.
    Reduced {
        /// New remaining fire ticks (> 0).
        new_fire_ticks: i64,
        /// Peak fire ticks for this episode.
        peak_fire_ticks: i64,
        /// Rendered actionbar text (`actionbar-trying`).
        actionbar: String,
    },
    /// Roll failed the configured chance check.
    Failed {
        /// Unchanged fire ticks (> 0).
        fire_ticks: i64,
        /// Peak fire ticks for this episode.
        peak_fire_ticks: i64,
        /// Rendered actionbar text (`actionbar-fail`).
        actionbar: String,
    },
}

/// Snapshot of runtime counters for `/sdr status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineStats {
    /// Number of players with active burning roll state tracked.
    pub active_players: usize,
    /// Total roll attempts processed.
    pub total_rolls: u64,
    /// Total successful fire reductions (including full extinguishes).
    pub successful_rolls: u64,
    /// Total times a player was fully extinguished.
    pub extinguished_count: u64,
}

/// Core concurrent engine for `stopdroproll`.
#[derive(Debug)]
pub struct StopDropRollEngine {
    data_dir: PathBuf,
    config_dir: RwLock<PathBuf>,
    config: RwLock<Arc<StopDropRollConfig>>,
    warnings: RwLock<Vec<String>>,
    states: DashMap<u128, PlayerRollState>,
    total_rolls: AtomicU64,
    successful_rolls: AtomicU64,
    extinguished_count: AtomicU64,
}

impl StopDropRollEngine {
    /// Creates a new engine loading `config.yml` from sibling legacy dir or `data_dir`.
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = resolve_config_dir(&data_dir);
        let loaded = load_from_dir(&cfg_dir);
        Self {
            data_dir,
            config_dir: RwLock::new(loaded.config_dir),
            config: RwLock::new(Arc::new(loaded.config)),
            warnings: RwLock::new(loaded.warnings),
            states: DashMap::new(),
            total_rolls: AtomicU64::new(0),
            successful_rolls: AtomicU64::new(0),
            extinguished_count: AtomicU64::new(0),
        }
    }

    /// Creates an engine directly from an in-memory config (useful for unit tests).
    #[must_use]
    pub fn from_config(config: StopDropRollConfig) -> Self {
        Self {
            data_dir: PathBuf::from("test_data"),
            config_dir: RwLock::new(PathBuf::from("test_cfg")),
            config: RwLock::new(Arc::new(config.normalized())),
            warnings: RwLock::new(Vec::new()),
            states: DashMap::new(),
            total_rolls: AtomicU64::new(0),
            successful_rolls: AtomicU64::new(0),
            extinguished_count: AtomicU64::new(0),
        }
    }

    /// Returns a cloned handle to the current configuration.
    #[must_use]
    pub fn config(&self) -> Arc<StopDropRollConfig> {
        Arc::clone(&self.config.read())
    }

    /// Returns the resolved configuration directory.
    #[must_use]
    pub fn config_dir(&self) -> PathBuf {
        self.config_dir.read().clone()
    }

    /// Returns non-fatal warnings from the most recent load/reload.
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.read().clone()
    }

    /// Reloads `config.yml` from disk and returns any warnings.
    pub fn reload(&self) -> Vec<String> {
        let cfg_dir = resolve_config_dir(&self.data_dir);
        let loaded = load_from_dir(&cfg_dir);
        *self.config_dir.write() = loaded.config_dir;
        *self.config.write() = Arc::new(loaded.config);
        *self.warnings.write() = loaded.warnings.clone();
        loaded.warnings
    }

    /// Clears tracked state for a player (e.g. on leave/death).
    pub fn clear_player(&self, player: Uuid) {
        self.states.remove(&player.to_u128());
    }

    /// Clears all tracked player states on plugin disable.
    pub fn shutdown(&self) {
        self.states.clear();
    }

    /// Returns current runtime statistics.
    #[must_use]
    pub fn stats(&self) -> EngineStats {
        EngineStats {
            active_players: self.states.len(),
            total_rolls: self.total_rolls.load(Ordering::Relaxed),
            successful_rolls: self.successful_rolls.load(Ordering::Relaxed),
            extinguished_count: self.extinguished_count.load(Ordering::Relaxed),
        }
    }

    /// Processes a sneak-down event using a real RNG sample.
    #[must_use]
    pub fn process_sneak(&self, player: Uuid, fire_ticks: i64, now: Instant) -> RollOutcome {
        let roll: f64 = rand::rng().random();
        self.process_sneak_with_roll(player, fire_ticks, now, roll)
    }

    /// Deterministic sneak-window state machine entrypoint.
    #[must_use]
    pub fn process_sneak_with_roll(
        &self,
        player: Uuid,
        fire_ticks: i64,
        now: Instant,
        roll: f64,
    ) -> RollOutcome {
        let key = player.to_u128();
        if fire_ticks <= 0 {
            self.states.remove(&key);
            return RollOutcome::NotBurning;
        }

        let cfg = self.config();
        let window = Duration::from_millis(cfg.window_millis);
        let cooldown = Duration::from_millis(cfg.cooldown_millis);

        let mut entry = self
            .states
            .entry(key)
            .or_insert_with(|| PlayerRollState::new(fire_ticks));
        let state = entry.value_mut();

        if fire_ticks > state.peak_fire_ticks {
            state.peak_fire_ticks = fire_ticks;
        }

        if cooldown > Duration::ZERO
            && let Some(last) = state.last_roll_at
            && now.saturating_duration_since(last) < cooldown
        {
            return RollOutcome::Cooldown;
        }

        if window > Duration::ZERO {
            state
                .sneak_times
                .retain(|t| now.saturating_duration_since(*t) <= window);
        } else {
            state.sneak_times.clear();
        }
        state.sneak_times.push(now);
        state.last_roll_at = Some(now);
        self.total_rolls.fetch_add(1, Ordering::Relaxed);

        let burst_extinguish =
            cfg.required_rolls > 0 && state.sneak_times.len() >= cfg.required_rolls as usize;
        if burst_extinguish {
            let actionbar = cfg.render_actionbar(&cfg.actionbar_success, 0, state.peak_fire_ticks);
            drop(entry);
            self.states.remove(&key);
            self.successful_rolls.fetch_add(1, Ordering::Relaxed);
            self.extinguished_count.fetch_add(1, Ordering::Relaxed);
            return RollOutcome::Extinguished {
                new_fire_ticks: 0,
                actionbar,
            };
        }

        let succeeded = roll < cfg.chance;
        if !succeeded {
            let actionbar =
                cfg.render_actionbar(&cfg.actionbar_fail, fire_ticks, state.peak_fire_ticks);
            return RollOutcome::Failed {
                fire_ticks,
                peak_fire_ticks: state.peak_fire_ticks,
                actionbar,
            };
        }

        let decrease = ((fire_ticks as f64) * cfg.fire_tick_decrease_percentage).ceil() as i64;
        let decrease = decrease.max(1);
        let new_fire_ticks = (fire_ticks - decrease).max(0);
        self.successful_rolls.fetch_add(1, Ordering::Relaxed);

        if new_fire_ticks <= EXTINGUISH_SNAP_TICKS {
            let actionbar = cfg.render_actionbar(&cfg.actionbar_success, 0, state.peak_fire_ticks);
            drop(entry);
            self.states.remove(&key);
            self.extinguished_count.fetch_add(1, Ordering::Relaxed);
            RollOutcome::Extinguished {
                new_fire_ticks: 0,
                actionbar,
            }
        } else {
            let peak = state.peak_fire_ticks;
            let actionbar = cfg.render_actionbar(&cfg.actionbar_trying, new_fire_ticks, peak);
            RollOutcome::Reduced {
                new_fire_ticks,
                peak_fire_ticks: peak,
                actionbar,
            }
        }
    }
}
