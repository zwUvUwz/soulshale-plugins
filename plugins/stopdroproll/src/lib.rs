//! `stopdroproll` — 1:1 native Rust Soulshale replacement for `DoomsStopDropNRoll-paper-1.0.0.jar`.
//!
//! Features:
//! - Direct 1:1 `config.yml` compatibility with sibling `../DoomsStopDropNRoll/config.yml`.
//! - Detects rapid sneak/stop-drop-and-roll while burning and reduces or extinguishes fire ticks.
//! - Configurable progress bar actionbar feedback (`trying`, `fail`, `success`), plus optional
//!   sound and particle feedback.
//! - Commands: `/sdr` and `/stopdroproll` (`reload`, `status`, `version`).
//! - Permissions: `stopdroproll.use` (`default: true`), `stopdroproll.admin` (`default: op`).

pub mod commands;
pub mod config;
pub mod engine;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use abi_support::i18n::I18n;
use soulshale_plugin::abi::Vec3;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;

use crate::engine::{RollOutcome, StopDropRollEngine};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "stopdroproll";

/// Main concurrent plugin handle for `stopdroproll`.
#[derive(Debug)]
pub struct StopDropRoll {
    /// Core thread-safe stop-drop-and-roll engine.
    pub engine: Arc<StopDropRollEngine>,
    /// Multi-language message catalog.
    pub i18n: Arc<I18n>,
}

impl ConcurrentPlugin for StopDropRoll {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/stopdroproll"));
        let engine = Arc::new(StopDropRollEngine::new(data_dir.clone()));
        let locale = engine.config().locale.clone();
        let i18n = Arc::new(I18n::load(
            &data_dir,
            &locale,
            &[("en", EN_YML), ("vi", VI_YML)],
        ));

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        Ok(Self { engine, i18n })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        for warn in self.engine.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }
        let cfg = self.engine.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, chance={}, decrease={}, crawl={})",
            env!("CARGO_PKG_VERSION"),
            self.engine.config_dir().display(),
            cfg.chance,
            cfg.fire_tick_decrease_percentage,
            cfg.crawl_mode,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        self.engine.shutdown();
        Ok(())
    }
}

fn register_events(load: &mut Load<StopDropRoll, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::PlayerToggleSneak>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            if e.is_cancelled() || !e.on() {
                return Ok(());
            }
            let player = e.player();
            if !commands::can_use(player) {
                return Ok(());
            }
            let entity = ctx.entity(player);
            let Ok(fire_ticks) = entity.fire_ticks() else {
                return Ok(());
            };
            if fire_ticks <= 0 {
                plugin.engine.clear_player(player);
                return Ok(());
            }

            let cfg = plugin.engine.config();
            let p = Player::new(player);
            let pos = entity.location().ok().map(|l| l.pos);

            match plugin.engine.process_sneak(player, fire_ticks, Instant::now()) {
                RollOutcome::NotBurning | RollOutcome::Cooldown => {}
                RollOutcome::Extinguished {
                    new_fire_ticks,
                    actionbar,
                } => {
                    let _ = entity.set_fire_ticks(new_fire_ticks);
                    let _ = p.action_bar(Text::legacy(&actionbar));
                    if let Some(pos) = pos {
                        play_feedback(&p, pos, &cfg.extinguish_sound, &cfg.extinguish_particle, 12);
                    }
                }
                RollOutcome::Reduced {
                    new_fire_ticks,
                    actionbar,
                    ..
                } => {
                    let _ = entity.set_fire_ticks(new_fire_ticks);
                    let _ = p.action_bar(Text::legacy(&actionbar));
                    if let Some(pos) = pos {
                        play_feedback(&p, pos, "", &cfg.extinguish_particle, 6);
                    }
                }
                RollOutcome::Failed { actionbar, .. } => {
                    let _ = p.action_bar(Text::legacy(&actionbar));
                }
            }
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            plugin.engine.clear_player(e.player());
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            plugin.engine.clear_player(e.player());
            Ok(())
        })?;

    Ok(())
}

fn play_feedback(player: &Player, pos: Vec3, sound: &str, particle: &str, count: i32) {
    if !sound.is_empty() {
        let _ = player.sound(sound, sound_source::PLAYER, pos, 0.7, 1.2);
    }
    if !particle.is_empty() && count > 0 {
        let delta = Vec3 {
            x: 0.35,
            y: 0.45,
            z: 0.35,
        };
        let _ = player.particles(particle, pos, delta, 0.02, count);
    }
}

soulshale_plugin::export_plugin!(concurrent StopDropRoll);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("stopdroproll.use", "Nằm/lăn để dập lửa khi đang cháy", "Stop, drop, and roll to extinguish fire", "/sdr", 1),
        ("stopdroproll.admin", "Quản trị và tải lại StopDropRoll", "Administer and reload StopDropRoll", "/sdr reload", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    use crate::config::{StopDropRollConfig, load_from_dir};
    use crate::engine::{RollOutcome, StopDropRollEngine};

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 0xDEAD, lo: n }
    }

    #[test]
    fn parse_real_lab_config_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\DoomsStopDropNRoll");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        let cfg = &loaded.config;
        assert!((cfg.chance - 0.5).abs() < f64::EPSILON);
        assert!((cfg.fire_tick_decrease_percentage - 0.2).abs() < f64::EPSILON);
        assert!(cfg.crawl_mode);
        assert_eq!(cfg.actionbar_trying, "&c♨ {progress} &c♨");
        assert_eq!(cfg.actionbar_fail, "&c♨ {progress} &c♨");
        assert_eq!(cfg.actionbar_success, "&a✔");
        assert_eq!(cfg.progress_length, 10);
        assert_eq!(cfg.progress_symbol_filled, "■");
        assert_eq!(cfg.progress_symbol_empty, "□");
        assert_eq!(cfg.progress_color_filled, "&c");
        assert_eq!(cfg.progress_color_empty, "&7");
    }

    #[test]
    fn progress_bar_renders_expected_symbols() {
        let cfg = StopDropRollConfig::default();
        assert_eq!(cfg.render_progress_bar(100, 100), "&c■■■■■■■■■■&7");
        assert_eq!(cfg.render_progress_bar(50, 100), "&c■■■■■&7□□□□□");
        assert_eq!(cfg.render_progress_bar(0, 100), "&c&7□□□□□□□□□□");
        assert_eq!(
            cfg.render_actionbar(&cfg.actionbar_trying, 50, 100),
            "&c♨ &c■■■■■&7□□□□□ &c♨"
        );
    }

    #[test]
    fn sneak_state_machine_probabilistic_reduce_fail_extinguish() {
        let cfg = StopDropRollConfig {
            chance: 0.5,
            fire_tick_decrease_percentage: 0.5,
            required_rolls: 0,
            cooldown_millis: 0,
            ..StopDropRollConfig::default()
        };
        let engine = StopDropRollEngine::from_config(cfg);
        let p = uid(1);
        let t0 = Instant::now();

        assert_eq!(
            engine.process_sneak_with_roll(p, 0, t0, 0.1),
            RollOutcome::NotBurning
        );

        // Fail roll (`0.8 >= 0.5`) keeps fire ticks unchanged.
        match engine.process_sneak_with_roll(p, 100, t0, 0.8) {
            RollOutcome::Failed { fire_ticks, .. } => assert_eq!(fire_ticks, 100),
            other => panic!("expected Failed, got {other:?}"),
        }

        // Successful roll (`0.2 < 0.5`) removes 50%.
        match engine.process_sneak_with_roll(p, 100, t0, 0.2) {
            RollOutcome::Reduced {
                new_fire_ticks,
                peak_fire_ticks,
                ..
            } => {
                assert_eq!(new_fire_ticks, 50);
                assert_eq!(peak_fire_ticks, 100);
            }
            other => panic!("expected Reduced, got {other:?}"),
        }

        // Low fire ticks snap to extinguished (`0`).
        match engine.process_sneak_with_roll(p, 2, t0, 0.1) {
            RollOutcome::Extinguished {
                new_fire_ticks,
                actionbar,
            } => {
                assert_eq!(new_fire_ticks, 0);
                assert_eq!(actionbar, "&a✔");
            }
            other => panic!("expected Extinguished, got {other:?}"),
        }

        let stats = engine.stats();
        assert_eq!(stats.active_players, 0);
        assert_eq!(stats.total_rolls, 3);
        assert_eq!(stats.successful_rolls, 2);
        assert_eq!(stats.extinguished_count, 1);
    }

    #[test]
    fn sneak_window_burst_and_cooldown() {
        let cfg = StopDropRollConfig {
            chance: 0.0,
            required_rolls: 3,
            window_millis: 1_000,
            cooldown_millis: 100,
            ..StopDropRollConfig::default()
        };
        let engine = StopDropRollEngine::from_config(cfg);
        let p = uid(7);
        let t0 = Instant::now();

        assert!(matches!(
            engine.process_sneak_with_roll(p, 80, t0, 0.9),
            RollOutcome::Failed { .. }
        ));
        // Inside cooldown.
        assert_eq!(
            engine.process_sneak_with_roll(p, 80, t0 + Duration::from_millis(50), 0.9),
            RollOutcome::Cooldown
        );
        // Second valid roll.
        assert!(matches!(
            engine.process_sneak_with_roll(p, 80, t0 + Duration::from_millis(200), 0.9),
            RollOutcome::Failed { .. }
        ));
        // Third valid roll inside window triggers burst extinguish.
        assert!(matches!(
            engine.process_sneak_with_roll(p, 80, t0 + Duration::from_millis(400), 0.9),
            RollOutcome::Extinguished {
                new_fire_ticks: 0,
                ..
            }
        ));
    }

    #[test]
    fn sneak_window_expires_old_sneaks() {
        let cfg = StopDropRollConfig {
            chance: 0.0,
            required_rolls: 2,
            window_millis: 500,
            cooldown_millis: 0,
            ..StopDropRollConfig::default()
        };
        let engine = StopDropRollEngine::from_config(cfg);
        let p = uid(9);
        let t0 = Instant::now();

        assert!(matches!(
            engine.process_sneak_with_roll(p, 60, t0, 0.9),
            RollOutcome::Failed { .. }
        ));
        // After window expires, count resets to 1 so it does not extinguish.
        assert!(matches!(
            engine.process_sneak_with_roll(p, 60, t0 + Duration::from_millis(700), 0.9),
            RollOutcome::Failed { .. }
        ));
        // Immediate next sneak hits 2 inside window and extinguishes.
        assert!(matches!(
            engine.process_sneak_with_roll(p, 60, t0 + Duration::from_millis(800), 0.9),
            RollOutcome::Extinguished {
                new_fire_ticks: 0,
                ..
            }
        ));
    }
}
