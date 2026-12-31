//! `glowfx` — 1:1 production native Rust Soulshale replacement for `FancyGlow-2.10.3`
//! with ZERO `packetevents` dependency.
//!
//! Features:
//! - Direct compatibility reader for sibling `../FancyGlow/config.yml` (fallback `data_dir()`).
//! - SQLite WAL persistence (`glowfx.db`) restoring active player glow across relogs.
//! - Native Soulshale 1.3 glow engine using `scoreboard::Team` colors + `EntityMut::set_glowing`
//!   supporting all 16 Minecraft team colors, `rainbow`, `flashing`, and optional `flashing_rainbow`.
//! - Disabled-world enforcement on join, world change, and command/GUI activation.
//! - Interactive 45-slot Glow Selector Chest GUI built with `abi_support::menu::OpenMenuTracker`.
//! - Full `/glow` (`/fancyglow`, `/fg`, `/eglow`) command suite & `fancyglow.*` permission matrix,
//!   including shorthand `/glow <color>` compatibility with DeluxeMenus `GLOWSHOP` menus.
//! - `%fancyglow_*%` placeholder expansion registered via `soulshale_plugin::services`.
//! - Exported `glowfx.v1` C-ABI service via `abi_support::service::provide`.

pub mod color;
pub mod commands;
pub mod config;
pub mod engine;
pub mod gui;
pub mod placeholders;
pub mod service;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;

use crate::engine::{GlowEngine, resolve_world_name};
use crate::gui::GlowMenuSession;
use crate::service::GlowServiceState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "glowfx";

/// Main concurrent plugin handle for `glowfx`.
#[derive(Debug)]
pub struct GlowFx {
    /// Core thread-safe glow state & tick engine.
    pub engine: Arc<GlowEngine>,
    /// Per-player open Glow Selector GUI tracker.
    pub gui_tracker: Arc<OpenMenuTracker<GlowMenuSession>>,
    /// Handle to the periodic 1-tick animation scheduler task.
    tick_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for GlowFx {
    fn load(load: &mut Load<Self, soulshale_plugin::Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/glowfx"));
        let engine = Arc::new(GlowEngine::new(data_dir)?);
        let gui_tracker = Arc::new(OpenMenuTracker::new());

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        gui::register_gui_events(load)?;
        register_lifecycle_events(load)?;

        let engine_for_svc = Arc::clone(&engine);
        service::set_global_state(Arc::new(GlowServiceState {
            engine: Arc::clone(&engine),
            on_mutate: Some(Arc::new(move |player| {
                engine_for_svc.sync_player_visual(None, player);
            })),
        }));
        service::provide()?;

        Ok(Self {
            engine,
            gui_tracker,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        for warn in self.engine.warnings() {
            soulshale_plugin::warn!("{PLUGIN_ID}: {warn}");
        }

        if let Err(err) = placeholders::register(Arc::clone(&self.engine)) {
            soulshale_plugin::debug!(
                "{PLUGIN_ID}: placeholder expansion registration skipped: {err}"
            );
        }

        // Lightweight 1-tick scheduler driving rainbow & flashing modes (no-op when none active).
        let engine_for_tick = Arc::clone(&self.engine);
        let task_id = scheduler::every(Owner::Global, 1, 1, move |_ctx| {
            engine_for_tick.on_server_tick();
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task_id);

        let cfg = self.engine.config();
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, persistent={}, rainbow={}t, flashing={}t, disabled_worlds={}, service={})",
            env!("CARGO_PKG_VERSION"),
            self.engine.config_dir().display(),
            cfg.persistent_mode,
            cfg.rainbow_update_interval,
            cfg.flashing_update_interval,
            cfg.disabled_worlds.len(),
            service::SERVICE_GLOWFX_V1,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task) = self.tick_task.lock().take() {
            let _ = task.cancel();
        }
        self.gui_tracker.clear();
        let _ = placeholders::unregister();
        let _ = service::withdraw();
        service::clear_global_state();
        self.engine.shutdown();
        Ok(())
    }
}

fn register_lifecycle_events(
    load: &mut Load<GlowFx, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let world_name = resolve_world_name(e.world());
            plugin
                .engine
                .on_player_join(ctx, e.player(), e.name(), &world_name);
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::MONITOR)
        .handle(|plugin, _ctx, e| {
            let player = e.player();
            plugin.gui_tracker.close(player);
            plugin.engine.on_player_leave(player, e.name());
            Ok(())
        })?;

    load.on::<event::PlayerChangeWorld>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            let new_world = resolve_world_name(e.to().world);
            plugin.engine.on_world_change(ctx, e.player(), &new_world);
            Ok(())
        })?;

    load.on::<event::PlayerRespawn>()
        .priority(Priority::MONITOR)
        .handle(|plugin, ctx, e| {
            plugin.engine.on_respawn(ctx, e.player());
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent GlowFx);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::mem::offset_of;
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use abi_support::service::validate_table_header;
    use soulshale_abi::{Bool, Str, StrBuf, status};

    use crate::color::{GlowColor, GlowMode, SpeedModifier, is_glowfx_team_name};
    use crate::commands::{
        PERM_ADMIN, PERM_ALL_COLORS, PERM_FLASHING, PERM_GUI, PERM_RAINBOW, PERM_RELOAD, PERM_SET,
        has_color_perm, has_flashing_perm, has_gui_perm, has_mode_perm, has_rainbow_perm,
        has_reload_perm, has_set_perm, suggest_args,
    };
    use crate::config::{GlowConfig, load_from_dir, load_from_disk, parse_config_yaml, render_text};
    use crate::engine::SetGlowOutcome;
    use crate::gui::{COLOR_SLOTS, GuiAction, MENU_SIZE, build_action_map, normalize_material_id};
    use crate::placeholders::resolve_placeholder;
    use crate::service::{GLOWFX_SERVICE_V1, GlowFxServiceV1, SERVICE_GLOWFX_V1, set_global_state};
    use crate::storage::{GlowStore, parse_uuid, uuid_to_dashed};

    fn uid(n: u64) -> Uuid {
        Uuid { hi: 0x1234, lo: n }
    }

    fn test_engine(cfg: GlowConfig) -> GlowEngine {
        let store = GlowStore::open_in_memory().expect("in-memory sqlite");
        GlowEngine::from_parts(
            PathBuf::from("test_data"),
            PathBuf::from("test_cfg"),
            cfg,
            store,
            Vec::new(),
        )
    }

    #[test]
    fn parse_real_lab_fancyglow_config_readonly() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\FancyGlow");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        // Test direct directory load
        let loaded = load_from_dir(lab_dir);
        assert!(
            loaded.warnings.is_empty(),
            "unexpected warnings: {:?}",
            loaded.warnings
        );
        let cfg = &loaded.config;
        assert_eq!(cfg.config_version, 6);
        assert!(cfg.persistent_mode);
        assert_eq!(cfg.rainbow_update_interval, 10);
        assert_eq!(cfg.flashing_update_interval, 6);
        assert!(cfg.open_glow_menu);
        assert!(!cfg.flash_rainbow);
        assert!(cfg.notify_updates);
        assert!(!cfg.auto_tag);
        assert_eq!(cfg.disabled_worlds, vec!["Example", "DisabledGlowWorld"]);
        assert!(cfg.is_world_disabled("example"));
        assert!(cfg.is_world_disabled("DisabledGlowWorld"));
        assert!(!cfg.is_world_disabled("world"));

        // Messages
        assert!(cfg.messages.no_permission.contains("permission"));
        assert!(cfg.messages.enable_glow.contains("enabled"));
        assert!(cfg.messages.disable_glow.contains("disabled"));
        assert!(cfg.messages.glow_status_true.contains("Glowing"));
        assert!(cfg.messages.glow_status_false.contains("Not glowing"));
        assert_eq!(cfg.messages.glow_status_none, "NONE");

        // Inventory GUI config
        assert!(cfg.inventory.title.contains("Select a glow color"));
        assert!(cfg.inventory.filler.enabled);
        assert_eq!(cfg.inventory.filler.material, "GRAY_STAINED_GLASS_PANE");
        assert_eq!(cfg.inventory.rainbow.slot, 39);
        assert_eq!(cfg.inventory.flashing.slot, 40);
        assert_eq!(cfg.inventory.status.slot, 41);
        assert!(!cfg.inventory.rainbow.texture.is_empty());
        assert!(!cfg.inventory.flashing.texture.is_empty());
        assert_eq!(cfg.inventory.status.lore_selected.len(), 2);
        assert_eq!(cfg.inventory.status.lore_click.len(), 1);

        // Verify MiniMessage rendering succeeds for every configured color name and message.
        for c in GlowColor::ALL {
            let rendered = render_text(cfg.color_display_mini(c));
            assert!(!rendered.as_str().is_empty());
        }
        assert!(!render_text(&cfg.inventory.rainbow.name).as_str().is_empty());
        assert!(!render_text(&cfg.inventory.flashing.name).as_str().is_empty());

        // Test sibling discovery (`../FancyGlow` from `plugins/glowfx`)
        let sibling_data = lab_dir.parent().expect("plugins dir").join("glowfx");
        let via_sibling = load_from_disk(&sibling_data);
        assert_eq!(via_sibling.config_dir, lab_dir);
        assert_eq!(via_sibling.config.rainbow_update_interval, 10);
    }

    #[test]
    fn all_16_colors_aliases_team_names_and_specs() {
        assert_eq!(GlowColor::ALL.len(), 16);
        let mut names = HashSet::new();
        let mut teams = HashSet::new();
        for c in GlowColor::ALL {
            assert!(names.insert(c.canonical_name()));
            assert!(teams.insert(c.team_name()));
            assert!(
                c.team_name().len() <= 16,
                "team name '{}' exceeds 16 chars",
                c.team_name()
            );
            assert!(is_glowfx_team_name(c.team_name()));
            assert_eq!(GlowColor::parse(c.canonical_name()), Some(c));
            assert_eq!(GlowColor::from_team_color(c.team_color()), c);
            assert_eq!(c.hex_string().len(), 7);
            assert!(c.permission_node().starts_with("fancyglow."));
        }
        assert!(!is_glowfx_team_name("t_000_tabteam"));

        // DeluxeMenus GLOWSHOP aliases
        assert_eq!(GlowColor::parse("darkred"), Some(GlowColor::DarkRed));
        assert_eq!(GlowColor::parse("darkgreen"), Some(GlowColor::DarkGreen));
        assert_eq!(GlowColor::parse("darkaqua"), Some(GlowColor::DarkAqua));
        assert_eq!(GlowColor::parse("darkblue"), Some(GlowColor::DarkBlue));
        assert_eq!(GlowColor::parse("darkgray"), Some(GlowColor::DarkGray));
        assert_eq!(GlowColor::parse("darkgrey"), Some(GlowColor::DarkGray));
        assert_eq!(GlowColor::parse("purple"), Some(GlowColor::DarkPurple));
        assert_eq!(GlowColor::parse("pink"), Some(GlowColor::LightPurple));
        assert_eq!(GlowColor::parse("grey"), Some(GlowColor::Gray));
        assert_eq!(GlowColor::parse("invalid_color_xyz"), None);

        // Mode specs including DeluxeMenus `rainbow slow`
        assert_eq!(
            GlowMode::parse_spec("rainbow slow"),
            Some((GlowMode::Rainbow, SpeedModifier::Slow))
        );
        assert_eq!(
            GlowMode::parse_spec("rainbow fast"),
            Some((GlowMode::Rainbow, SpeedModifier::Fast))
        );
        assert_eq!(
            GlowMode::parse_spec("flashing:aqua"),
            Some((GlowMode::Flashing(GlowColor::Aqua), SpeedModifier::Normal))
        );
        assert_eq!(
            GlowMode::parse_spec("flashing gold"),
            Some((GlowMode::Flashing(GlowColor::Gold), SpeedModifier::Normal))
        );
        assert_eq!(
            GlowMode::parse_spec("off"),
            Some((GlowMode::None, SpeedModifier::Normal))
        );
        assert_eq!(
            GlowMode::parse_spec("none"),
            Some((GlowMode::None, SpeedModifier::Normal))
        );
        assert_eq!(GlowMode::parse_spec("bogus"), None);
    }

    #[test]
    fn rainbow_and_flashing_tick_progression() {
        let cfg = GlowConfig {
            rainbow_update_interval: 4,
            flashing_update_interval: 3,
            flash_rainbow: true,
            ..GlowConfig::default()
        };
        let engine = test_engine(cfg);

        let p_rainbow = uid(1);
        let p_slow = uid(2);
        let p_flash = uid(3);
        let p_both = uid(4);

        engine.set_mode_in_memory(
            p_rainbow,
            "Rain",
            "world",
            GlowMode::Rainbow,
            SpeedModifier::Normal,
            false,
        );
        engine.set_mode_in_memory(
            p_slow,
            "Slow",
            "world",
            GlowMode::Rainbow,
            SpeedModifier::Slow,
            false,
        );
        engine.set_mode_in_memory(
            p_flash,
            "Flash",
            "world",
            GlowMode::Flashing(GlowColor::Aqua),
            SpeedModifier::Normal,
            false,
        );
        engine.set_mode_in_memory(
            p_both,
            "Both",
            "world",
            GlowMode::FlashingRainbow,
            SpeedModifier::Normal,
            false,
        );

        assert_eq!(
            engine.get_effective_color(p_rainbow),
            Some(GlowColor::RAINBOW_CYCLE[0])
        );
        assert!(engine.get_state(p_flash).expect("flash").should_entity_glow());

        // Tick 1..2: nothing fires
        assert!(engine.advance_tick(1).is_empty());
        assert!(engine.advance_tick(2).is_empty());

        // Tick 3: flashing players toggle OFF
        let t3 = engine.advance_tick(3);
        assert_eq!(t3.len(), 2);
        assert!(!engine.get_state(p_flash).expect("flash").should_entity_glow());
        assert!(!engine.get_state(p_both).expect("both").should_entity_glow());

        // Tick 4: normal rainbow advances to index 1, slow rainbow (8t) still at index 0
        let t4 = engine.advance_tick(4);
        assert_eq!(t4.len(), 2);
        assert_eq!(
            engine.get_effective_color(p_rainbow),
            Some(GlowColor::RAINBOW_CYCLE[1])
        );
        assert_eq!(
            engine.get_effective_color(p_slow),
            Some(GlowColor::RAINBOW_CYCLE[0])
        );

        // Tick 6: flashing toggles back ON
        let _ = engine.advance_tick(6);
        assert!(engine.get_state(p_flash).expect("flash").should_entity_glow());

        // Tick 8: normal rainbow advances to index 2, slow rainbow advances to index 1
        let _ = engine.advance_tick(8);
        assert_eq!(
            engine.get_effective_color(p_rainbow),
            Some(GlowColor::RAINBOW_CYCLE[2])
        );
        assert_eq!(
            engine.get_effective_color(p_slow),
            Some(GlowColor::RAINBOW_CYCLE[1])
        );

        // Verify wrap-around across all 12 RAINBOW_CYCLE entries
        for step in 3..=14 {
            let _ = engine.advance_tick(step * 4);
        }
        assert_eq!(
            engine.get_effective_color(p_rainbow),
            Some(GlowColor::RAINBOW_CYCLE[14 % GlowColor::RAINBOW_CYCLE.len()])
        );
    }

    #[test]
    fn disabled_worlds_and_flash_rainbow_policy() {
        let cfg = GlowConfig {
            disabled_worlds: vec!["PvP_Arena".to_owned(), "DisabledGlowWorld".to_owned()],
            flash_rainbow: false,
            ..GlowConfig::default()
        };
        let engine = test_engine(cfg);

        let p = uid(10);
        // Blocked in disabled world (case-insensitive)
        assert_eq!(
            engine.set_mode_in_memory(
                p,
                "Steve",
                "pvp_arena",
                GlowMode::Static(GlowColor::Red),
                SpeedModifier::Normal,
                false,
            ),
            SetGlowOutcome::WorldDisabled
        );

        // Allowed in normal world
        assert_eq!(
            engine.set_mode_in_memory(
                p,
                "Steve",
                "world",
                GlowMode::Rainbow,
                SpeedModifier::Normal,
                false,
            ),
            SetGlowOutcome::Updated(GlowMode::Rainbow)
        );

        // Flash + Rainbow blocked when `Flash_Rainbow: false`
        assert_eq!(
            engine.toggle_flashing_in_memory(p, "Steve", "world", SpeedModifier::Normal),
            SetGlowOutcome::FlashRainbowDisallowed
        );

        // Entering disabled world suppresses visuals without losing mode
        assert_eq!(engine.apply_world_change(p, "DisabledGlowWorld"), (true, true));
        assert!(engine.get_state(p).expect("state").suppressed_by_world);
        assert_eq!(engine.get_effective_color(p), None);
        assert!(!engine.get_state(p).expect("state").should_entity_glow());
        // Ticks do not emit visual updates while suppressed
        assert!(engine.advance_tick(10).is_empty());

        // Leaving disabled world restores glow
        assert_eq!(engine.apply_world_change(p, "world"), (true, false));
        assert!(!engine.get_state(p).expect("state").suppressed_by_world);
        assert!(engine.get_effective_color(p).is_some());
        assert!(engine.get_state(p).expect("state").should_entity_glow());
    }

    #[test]
    fn permission_matrix_matches_fancyglow() {
        assert!(has_color_perm(|p| p == PERM_ADMIN, GlowColor::Red));
        assert!(has_color_perm(|p| p == "fancyglow.*", GlowColor::Gold));
        assert!(has_color_perm(|p| p == PERM_ALL_COLORS, GlowColor::Aqua));
        assert!(has_color_perm(|p| p == "fancyglow.dark_red", GlowColor::DarkRed));
        assert!(!has_color_perm(|p| p == "fancyglow.dark_red", GlowColor::Red));

        assert!(has_rainbow_perm(|p| p == PERM_RAINBOW));
        assert!(!has_rainbow_perm(|p| p == PERM_ALL_COLORS));

        assert!(has_flashing_perm(|p| p == PERM_FLASHING));
        assert!(!has_flashing_perm(|p| p == PERM_RAINBOW));

        assert!(has_gui_perm(|p| p == PERM_GUI));
        assert!(has_set_perm(|p| p == PERM_SET));
        assert!(has_reload_perm(|p| p == PERM_RELOAD));

        assert!(has_mode_perm(
            |p| p == PERM_FLASHING || p == "fancyglow.blue",
            GlowMode::Flashing(GlowColor::Blue)
        ));
        assert!(!has_mode_perm(
            |p| p == PERM_FLASHING,
            GlowMode::Flashing(GlowColor::Blue)
        ));
        assert!(has_mode_perm(|_| false, GlowMode::None));
    }

    #[test]
    fn sqlite_wal_persistence_and_relog_restore_round_trip() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "glowfx_wal_test_{}",
            uuid::Uuid::new_v4().simple()
        ));
        let db_path = tmp_dir.join("glowfx.db");

        let p1 = uid(101);
        let p2 = uid(102);
        let p3 = uid(103);
        assert_eq!(parse_uuid(&uuid_to_dashed(p1)).map(Uuid::to_u128), Some(p1.to_u128()));

        {
            let store = GlowStore::open(&db_path).expect("open WAL db");
            assert_eq!(
                store.journal_mode().expect("journal mode").to_ascii_lowercase(),
                "wal"
            );
            store
                .set(p1, GlowMode::Static(GlowColor::LightPurple), SpeedModifier::Normal)
                .expect("set p1");
            store
                .set(p2, GlowMode::Rainbow, SpeedModifier::Slow)
                .expect("set p2");
            store
                .set(p3, GlowMode::Flashing(GlowColor::Gold), SpeedModifier::Fast)
                .expect("set p3");
            assert_eq!(store.count().expect("count"), 3);
        }

        // Reopen DB from disk (simulating server restart / relog)
        let reopened = GlowStore::open(&db_path).expect("reopen WAL db");
        let all = reopened.load_all().expect("load_all");
        assert_eq!(all.len(), 3);

        let engine = GlowEngine::from_parts(
            tmp_dir.clone(),
            tmp_dir.clone(),
            GlowConfig::default(),
            reopened,
            Vec::new(),
        );
        assert_eq!(
            engine.register_player_join(p1, "Alice", "world"),
            Some(GlowMode::Static(GlowColor::LightPurple))
        );
        assert_eq!(
            engine.register_player_join(p2, "Bob", "world"),
            Some(GlowMode::Rainbow)
        );
        assert_eq!(
            engine.get_state(p2).expect("bob").speed,
            SpeedModifier::Slow
        );
        assert_eq!(
            engine.register_player_join(p3, "Cara", "world"),
            Some(GlowMode::Flashing(GlowColor::Gold))
        );
        assert_eq!(engine.active_count(), 3);

        // Clearing removes from SQLite
        assert_eq!(
            engine.set_mode_in_memory(p1, "Alice", "world", GlowMode::None, SpeedModifier::Normal, true),
            SetGlowOutcome::Disabled
        );
        assert_eq!(engine.store().get(p1).expect("get p1"), None);
        assert_eq!(engine.store().count().expect("count"), 2);

        drop(engine);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn placeholder_outputs_match_fancyglow_spec() {
        let cfg = GlowConfig {
            disabled_worlds: vec!["blocked".to_owned()],
            ..GlowConfig::default()
        };
        let engine = test_engine(cfg);
        let p = uid(200);

        // Not glowing
        assert_eq!(resolve_placeholder(&engine, Some(p), "color").as_deref(), Some(""));
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "color_name").as_deref(),
            Some("NONE")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "status").as_deref(),
            Some("false")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "status_formatted").as_deref(),
            Some("<red>Not glowing! ❌")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "mode").as_deref(),
            Some("none")
        );
        assert_eq!(resolve_placeholder(&engine, Some(p), "unknown_key"), None);

        // Static red glow
        engine.set_mode_in_memory(
            p,
            "Toka",
            "world",
            GlowMode::Static(GlowColor::Red),
            SpeedModifier::Normal,
            false,
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "color").as_deref(),
            Some("&c")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "color_name").as_deref(),
            Some("Red")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "status").as_deref(),
            Some("true")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "status_formatted").as_deref(),
            Some("<green>Glowing! ✔</green>")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "mode").as_deref(),
            Some("red")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "hex").as_deref(),
            Some("#ff5555")
        );
        assert_eq!(
            resolve_placeholder(&engine, None, "active_count").as_deref(),
            Some("1")
        );

        // Rainbow mode
        engine.set_mode_in_memory(
            p,
            "Toka",
            "world",
            GlowMode::Rainbow,
            SpeedModifier::Normal,
            false,
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "mode").as_deref(),
            Some("rainbow")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "color_name").as_deref(),
            Some("Rainbow")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "color").as_deref(),
            Some(GlowColor::RAINBOW_CYCLE[0].legacy_ampersand())
        );

        // Disabled world reports inactive status
        engine.apply_world_change(p, "blocked");
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "status").as_deref(),
            Some("false")
        );
        assert_eq!(
            resolve_placeholder(&engine, Some(p), "mode").as_deref(),
            Some("none")
        );
    }

    #[test]
    fn glowfx_v1_abi_layout_and_callbacks() {
        assert_eq!(SERVICE_GLOWFX_V1, "glowfx.v1");
        assert_eq!(offset_of!(GlowFxServiceV1, header), 0);

        let engine = Arc::new(test_engine(GlowConfig::default()));
        let mutations = Arc::new(AtomicUsize::new(0));
        let m_cb = Arc::clone(&mutations);
        set_global_state(Arc::new(GlowServiceState {
            engine: Arc::clone(&engine),
            on_mutate: Some(Arc::new(move |_| {
                m_cb.fetch_add(1, Ordering::Relaxed);
            })),
        }));

        let raw_ptr = (&raw const GLOWFX_SERVICE_V1).cast::<c_void>();
        // SAFETY: `GLOWFX_SERVICE_V1` is a valid static `#[repr(C)]` service table.
        let svc = unsafe { validate_table_header::<GlowFxServiceV1>(raw_ptr, 1, 1) }
            .expect("valid glowfx.v1 table");

        let player = uid(500);
        let mut count: u32 = 99;
        assert_eq!((svc.active_count)(ptr::null_mut()), status::INVALID_ARGUMENT);
        assert_eq!((svc.active_count)(&raw mut count), status::OK);
        assert_eq!(count, 0);

        // Initial mode is "none"
        let mut buf = [0u8; 64];
        let mut sb = StrBuf {
            ptr: buf.as_mut_ptr(),
            len: 0,
            cap: buf.len(),
        };
        // SAFETY: `sb` points to a valid 64-byte stack buffer.
        assert_eq!(unsafe { (svc.get_glow_mode)(player, &raw mut sb) }, status::OK);
        assert_eq!(std::str::from_utf8(&buf[..sb.len]).expect("utf8"), "none");

        // Set flashing:aqua via C-ABI
        // SAFETY: string literal is valid UTF-8 for the duration of the call.
        let set_st = unsafe { (svc.set_glow_mode)(player, Str::new("flashing:aqua")) };
        assert_eq!(set_st, status::OK);
        assert_eq!(mutations.load(Ordering::Relaxed), 1);

        assert_eq!((svc.active_count)(&raw mut count), status::OK);
        assert_eq!(count, 1);

        // Buffer-too-small check
        let mut tiny = [0u8; 4];
        let mut tiny_sb = StrBuf {
            ptr: tiny.as_mut_ptr(),
            len: 0,
            cap: tiny.len(),
        };
        // SAFETY: `tiny_sb` points to a valid 4-byte stack buffer.
        let tiny_st = unsafe { (svc.get_glow_mode)(player, &raw mut tiny_sb) };
        assert_eq!(tiny_st, status::BUFFER_TOO_SMALL);
        assert_eq!(tiny_sb.len, "flashing:aqua".len());

        // Full read
        sb.len = 0;
        // SAFETY: `sb` points to a valid 64-byte stack buffer.
        let read_st = unsafe { (svc.get_glow_mode)(player, &raw mut sb) };
        assert_eq!(read_st, status::OK);
        assert_eq!(
            std::str::from_utf8(&buf[..sb.len]).expect("utf8"),
            "flashing:aqua"
        );

        // Invalid mode rejected
        // SAFETY: string literal is valid UTF-8 for the duration of the call.
        let bad_st = unsafe { (svc.set_glow_mode)(player, Str::new("not_a_real_mode")) };
        assert_eq!(bad_st, status::INVALID_ARGUMENT);

        // Clear glow
        let mut cleared: Bool = 0;
        assert_eq!((svc.clear_glow)(player, &raw mut cleared), status::OK);
        assert_eq!(cleared, 1);
        assert_eq!(mutations.load(Ordering::Relaxed), 2);
        assert_eq!((svc.clear_glow)(player, &raw mut cleared), status::OK);
        assert_eq!(cleared, 0);
        assert_eq!((svc.active_count)(&raw mut count), status::OK);
        assert_eq!(count, 0);
    }

    #[test]
    fn gui_layout_suggestions_and_partial_yaml_defaults() {
        let cfg = GlowConfig::default();
        assert_eq!(COLOR_SLOTS.len(), 16);
        let actions = build_action_map(&cfg);
        // 16 colors + Rainbow (39) + Flashing (40) + Status/Disable (41) = 19 unique slots
        assert_eq!(actions.len(), 19);
        for &(slot, color) in &COLOR_SLOTS {
            assert!(slot < MENU_SIZE);
            assert_eq!(actions.get(&slot), Some(&GuiAction::SelectColor(color)));
        }
        assert_eq!(actions.get(&39), Some(&GuiAction::ToggleRainbow));
        assert_eq!(actions.get(&40), Some(&GuiAction::ToggleFlashing));
        assert_eq!(actions.get(&41), Some(&GuiAction::DisableGlow));
        assert_eq!(
            normalize_material_id("GRAY_STAINED_GLASS_PANE"),
            "minecraft:gray_stained_glass_pane"
        );

        let top_sug = suggest_args("da");
        assert!(top_sug.contains(&"dark_red".to_owned()));
        assert!(top_sug.contains(&"dark_blue".to_owned()));
        let color_sug = suggest_args("color r");
        assert!(color_sug.contains(&"red".to_owned()));
        assert!(color_sug.contains(&"rainbow".to_owned()));

        let partial = parse_config_yaml("Persistent_Mode: false\nRainbow_Update_Interval: 0\n")
            .expect("partial yaml");
        assert!(!partial.persistent_mode);
        assert_eq!(partial.rainbow_update_interval, 1); // clamped >= 1
        assert_eq!(partial.flashing_update_interval, 6); // default preserved
    }
}
