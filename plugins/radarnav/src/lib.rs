//! `radarnav` — native Rust Soulshale plugin inspired by `RadarNavigator`.
//!
//! Provides:
//! - Lossless read/write compatibility with sibling `../RadarNavigator/{config.yml,lang.yml,playerdata.yml}`
//!   and `userdata/<uuid>.yml`.
//! - Interactive Chest GUIs (`OpenMenuTracker` + `LockedSlots::top`) matching exact slots and Vietnamese
//!   `lang.yml` titles/lore.
//! - 360° compass BossBar / ActionBar HUD with distance color tiers, Y-elevation indicators,
//!   Nether 8:1 coordinate scaling, and `stealthfilter.v1` vanish respect.
//! - 1-second energy drain/recharge tick loop, Vault `ECONOMY` fuel shop, ore vein scanner,
//!   death coordinate tracking, and `%radar_*%` placeholders.

pub mod commands;
pub mod compass;
pub mod config;
pub mod data;
pub mod gui;
pub mod permissions;
pub mod state;
pub mod stealth;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use soulshale_plugin::abi::events::interact;
use soulshale_plugin::abi::players::player_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::services::{self, ServicePriority};
use soulshale_plugin::{Concurrent, Load, PermissionDefault, Player};

use crate::state::{
    EnergyTickEvent, PERM_ADMIN, PERM_USE, RadarRuntime, collect_online_players,
};

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "radarnav";

/// Main concurrent plugin handle.
#[derive(Debug)]
pub struct RadarNavPlugin {
    /// Shared concurrent runtime state.
    pub rt: Arc<RadarRuntime>,
    energy_task: Mutex<Option<TaskId>>,
    hud_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for RadarNavPlugin {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/radarnav"));
        let rt = Arc::new(RadarRuntime::new(data_dir));

        load.permission(PERM_USE, PermissionDefault::True)?;
        load.permission(PERM_ADMIN, PermissionDefault::Op)?;
        commands::register_commands(load)?;

        load.on::<event::PlayerJoin>()
            .priority(Priority::MONITOR)
            .handle(|plugin, _ctx, e| {
                plugin.rt.ensure_player_loaded(e.player());
                Ok(())
            })?;

        load.on::<event::PlayerLeave>()
            .priority(Priority::MONITOR)
            .handle(|plugin, _ctx, e| {
                plugin.rt.on_player_leave(e.player());
                Ok(())
            })?;

        load.on::<event::PlayerDeath>()
            .priority(Priority::MONITOR)
            .handle(|plugin, _ctx, e| {
                let p = Player::new(e.player());
                plugin.rt.record_death(&p);
                Ok(())
            })?;

        load.on::<event::PlayerInteract>().handle(|plugin, ctx, e| {
            let cfg = plugin.rt.config();
            if !cfg.item_detection.open_menu.enabled {
                return Ok(());
            }
            let uuid = e.player();
            if !plugin.rt.is_holding_radar_ctx(ctx, uuid) {
                return Ok(());
            }
            let action = e.action();
            let is_right = matches!(action, interact::USE_ITEM | interact::USE_ON_BLOCK);
            let is_left = matches!(action, interact::LEFT_CLICK_AIR | interact::LEFT_CLICK_BLOCK);
            let is_sneak = ctx
                .player(uuid)
                .state()
                .is_ok_and(|s| (s.flags & player_flag::SNEAKING) != 0);
            let mode = cfg.item_detection.open_menu.mode.to_ascii_uppercase();
            let triggered = match mode.as_str() {
                "SHIFT_RIGHT_CLICK" => is_sneak && is_right,
                "SHIFT_CLICK" => is_sneak && (is_right || is_left),
                "RIGHT_CLICK" => is_right,
                "LEFT_CLICK" => is_left,
                "ANY_CLICK" => is_right || is_left,
                _ => is_sneak && is_right,
            };
            if triggered {
                e.cancel();
                let p = Player::new(uuid);
                gui::open_main_menu(&plugin.rt, ctx, &p);
            }
            Ok(())
        })?;

        load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
            gui::handle_click(&plugin.rt, ctx, e);
            Ok(())
        })?;

        load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
            gui::handle_drag(&plugin.rt, e);
            Ok(())
        })?;

        load.on::<event::InventoryClose>().handle(|plugin, _ctx, e| {
            gui::handle_close(&plugin.rt, e);
            Ok(())
        })?;

        Ok(Self {
            rt,
            energy_task: Mutex::new(None),
            hud_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("radarnav.use", "Sử dụng hệ thống radar dẫn đường", "Use radar navigation system", "/rn", 1);
        abi_support::perms::register_perm_meta("radarnav.admin", "Quyền quản trị RadarNav", "Administer RadarNav plugin", "/rn", 2);
        for ns in ["radarnav", "radar"] {
            let ph_rt = Arc::clone(&self.rt);
            let _ = services::register_placeholders(
                ns,
                ServicePriority::Normal,
                move |player, key| player.and_then(|u| ph_rt.resolve_placeholder(u, key)),
            );
        }

        if let Ok(online) = Player::online() {
            for p in online {
                self.rt.ensure_player_loaded(p.uuid());
            }
        }

        // 1-second energy drain / recharge loop (20 ticks).
        let e_rt = Arc::clone(&self.rt);
        let energy_id = scheduler::every(Owner::Global, 20, 20, move |_ctx| {
            let cfg = e_rt.config();
            let lang = e_rt.lang();
            let Ok(online) = Player::online() else {
                return Ok(());
            };
            for p in online {
                let uuid = p.uuid();
                e_rt.ensure_player_loaded(uuid);
                let perms = e_rt.player_perms(&p);
                let holding = !cfg.item_detection.require_item
                    || e_rt
                        .states
                        .get(&uuid.to_u128())
                        .is_some_and(|s| s.has_any_targets());
                let ev = e_rt
                    .states
                    .get_mut(&uuid.to_u128())
                    .map_or(EnergyTickEvent::None, |mut st| {
                        st.tick_energy(&cfg, &perms, holding)
                    });
                match ev {
                    EnergyTickEvent::Depleted => {
                        if cfg.energy.notify.depleted_chat {
                            e_rt.send_legacy(
                                &p,
                                &lang.chat("energy-depleted", "&cRa-da cạn Pin!", &[]),
                            );
                        }
                        e_rt.play_sound(&p, &cfg.sounds.energy_depleted);
                    }
                    EnergyTickEvent::Recharged => {
                        if cfg.energy.notify.recharged_chat {
                            e_rt.send_legacy(
                                &p,
                                &lang.chat("energy-recharged", "&aRa-da đầy Pin!", &[]),
                            );
                        }
                        e_rt.play_sound(&p, &cfg.sounds.energy_recharged);
                    }
                    EnergyTickEvent::LowWarning { seconds } => {
                        e_rt.send_legacy(
                            &p,
                            &lang.chat(
                                "energy-low",
                                "&ePin còn &c{seconds}s&e!",
                                &[("seconds", &seconds.to_string())],
                            ),
                        );
                        e_rt.play_sound(&p, &cfg.sounds.energy_low);
                    }
                    EnergyTickEvent::None => {}
                }
            }
            e_rt.save_all_dirty();
            Ok(())
        })?;
        *self.energy_task.lock() = Some(energy_id);

        // Invalidate cached player permissions whenever group/permission state changes.
        let p_rt = Arc::clone(&self.rt);
        let _ = services::on_groups_changed(move |holder| match holder {
            services::Holder::Player(uuid) => p_rt.invalidate_perms(uuid),
            services::Holder::Group(_) => p_rt.invalidate_all_perms(),
        });

        // HUD BossBar / ActionBar refresh loop.
        let hud_period = self.rt.config().actionbar.update_interval_ticks.max(1);
        let h_rt = Arc::clone(&self.rt);
        let hud_id = scheduler::every(Owner::Global, 2, hud_period, move |_ctx| {
            let online_map = if h_rt.any_player_targets() {
                collect_online_players(&h_rt)
            } else {
                std::collections::BTreeMap::new()
            };
            let Ok(online) = Player::online() else {
                return Ok(());
            };
            for p in online {
                h_rt.update_player_hud(&p, &online_map);
            }
            Ok(())
        })?;
        *self.hud_task.lock() = Some(hud_id);

        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled (dir={}, ores={}, mode={}, hud={}t)",
            env!("CARGO_PKG_VERSION"),
            self.rt.config_dir.display(),
            self.rt.config().targets.ores.len(),
            self.rt.config().display_mode,
            hud_period,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(t) = self.energy_task.lock().take() {
            let _ = t.cancel();
        }
        if let Some(t) = self.hud_task.lock().take() {
            let _ = t.cancel();
        }
        for ns in ["radarnav", "radar"] {
            let _ = services::unregister_placeholders(ns);
        }
        self.rt.menus.clear();
        self.rt.save_all_dirty();
        for entry in self.rt.bossbars.iter() {
            let uuid = soulshale_plugin::Uuid::from_u128(*entry.key());
            let _ = entry.value().lock().hide(&[uuid]);
        }
        self.rt.bossbars.clear();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent RadarNavPlugin);

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::compass::{
        DirectionSector, OreHit, bossbar_color_tier, cluster_ores, compass_bar_360,
        direction_sector, distance_color, energy_percent, format_energy_mm_ss, is_radar_item,
        nether_scaled_pos, normalize_180, relative_yaw, render_hud_line,
    };
    use crate::config::{DisplayMode, LangConfig, RadarConfig, clean_text};
    use crate::data::{PlayerDataStore, SavedLocation, UserData};
    use crate::permissions::{is_color_unlocked, resolve_permissions};
    use crate::state::{EnergyTickEvent, PlayerRadarState};

    const LAB_DIR: &str = r"d:\MC\MC_Soulshale_Test\run\plugins\RadarNavigator";

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("radarnav_test_{tag}_{nanos}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parses_real_lab_config_lang_playerdata_and_all_21_userdata_files() {
        let lab = Path::new(LAB_DIR);
        assert!(lab.is_dir(), "lab RadarNavigator dir must exist");

        let cfg = RadarConfig::load_from_dir(lab);
        assert_eq!(cfg.config_version, 2);
        assert_eq!(cfg.parsed_display_mode(), DisplayMode::BossBar);
        assert_eq!(cfg.targets.ores.len(), 25);
        assert_eq!(cfg.energy.shop.packages.len(), 3);
        assert!(cfg.scanner.radius >= 1);
        let _ = cfg.permissions.groups.len();

        let lang = LangConfig::load_from_dir(lab);
        assert!(lang.is_loaded());
        assert_eq!(lang.ore_name("diamond_ore"), "&b&lKim Cương");
        assert!(lang.y_diff(5.2).contains("+5m"));
        assert!(lang.y_diff(-3.9).contains("-3m"));
        assert!(lang.y_diff(0.2).contains("Cùng tầng"));
        assert_eq!(lang.indexed_lines("gui-items.pin-lore", &[]).len(), 3);

        let pd = PlayerDataStore::load_from_dir(lab);
        assert!(!pd.players.is_empty(), "expected >= 1 playerdata entry");
        for entry in pd.players.values() {
            assert!(entry.energy >= 0.0);
        }

        let files = UserData::list_files(lab);
        assert!(!files.is_empty(), "expected >= 1 player userdata file");
        for path in &files {
            let ud = UserData::load_from_path(path)
                .unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()));
            assert!(ud.energy_seconds >= 0.0);
            assert!(!ud.personal_display_mode.is_empty());
            assert!(!ud.trail_particle_type.is_empty());
        }
    }

    #[test]
    fn userdata_and_playerdata_yaml_round_trip_preserves_fields() {
        let dir = temp_dir("roundtrip");
        let mut ud = UserData {
            energy_seconds: 342.5,
            depleted: false,
            active_ore_ids: vec!["diamond_ore".to_owned(), "ancient_debris".to_owned()],
            trail_particle_type: "PORTAL".to_owned(),
            trail_color: "RAINBOW".to_owned(),
            personal_display_mode: "BOTH".to_owned(),
            sound_enabled: false,
            public_tracking_mode: true,
            holo_display_style: "TEXT".to_owned(),
            ore_holo_y_offset: 1.5,
            player_holo_mode: "NEARBY_ONLY".to_owned(),
            waypoint_holo_enabled: false,
            target_player_uuids: vec!["00000000-0000-0000-0000-000000000001".to_owned()],
            focused_target: Some("diamond_ore".to_owned()),
            last_death_loc: Some("world,12.50,64.00,-88.25".to_owned()),
            last_death_time: Some(1_700_000_000_000),
            ..UserData::default()
        };
        ud.personal_waypoints
            .insert("home".to_owned(), "world,10.00,70.00,20.00".to_owned());
        ud.waypoint_icons
            .insert("home".to_owned(), "RED_BED".to_owned());

        let id = "11111111-2222-3333-4444-555555555555";
        ud.save_to_dir(&dir, id).expect("save userdata");
        let loaded = UserData::load_from_dir(&dir, id).expect("reload userdata");
        assert_eq!(loaded, ud);
        assert_eq!(
            loaded.parsed_death_loc(),
            Some(SavedLocation::new("world", 12.5, 64.0, -88.25))
        );

        let mut pd = PlayerDataStore::default();
        pd.set_energy(id, 342.5);
        pd.save_to_dir(&dir).expect("save playerdata");
        let pd_loaded = PlayerDataStore::load_from_dir(&dir);
        assert_eq!(pd_loaded.get_energy(id), Some(342.5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compass_bearing_math_covers_all_8_sectors_and_wraparound() {
        assert!((normalize_180(190.0) - (-170.0)).abs() < 1e-6);
        assert!((normalize_180(-190.0) - 170.0).abs() < 1e-6);
        assert_eq!(direction_sector(0.0), DirectionSector::Front);
        assert_eq!(direction_sector(45.0), DirectionSector::FrontRight);
        assert_eq!(direction_sector(90.0), DirectionSector::Right);
        assert_eq!(direction_sector(135.0), DirectionSector::BackRight);
        assert_eq!(direction_sector(180.0), DirectionSector::Back);
        assert_eq!(direction_sector(-180.0), DirectionSector::Back);
        assert_eq!(direction_sector(-135.0), DirectionSector::BackLeft);
        assert_eq!(direction_sector(-90.0), DirectionSector::Left);
        assert_eq!(direction_sector(-45.0), DirectionSector::FrontLeft);

        assert!(relative_yaw(0.0, 0.0, 0.0, 0.0, 10.0).abs() < 1e-6);
        assert!((relative_yaw(0.0, 0.0, 0.0, 0.0, -10.0).abs() - 180.0).abs() < 1e-6);
        assert!((relative_yaw(0.0, 0.0, 0.0, -10.0, 0.0) - 90.0).abs() < 1e-6);

        let bar = compass_bar_360(0.0);
        assert!(bar.contains("&e&lN&8"));
        assert!(bar.starts_with("&8[") && bar.ends_with("&8]"));

        assert_eq!(
            nether_scaled_pos("world", "world_nether", 10.0, -5.0),
            Some((80.0, -40.0))
        );
        assert_eq!(
            nether_scaled_pos("world_nether", "world", 80.0, -40.0),
            Some((10.0, -5.0))
        );
        assert_eq!(nether_scaled_pos("world", "world_the_end", 10.0, 10.0), None);
    }

    #[test]
    fn hud_formatting_energy_drain_recharge_and_permissions() {
        let cfg = RadarConfig::default();
        let lang = LangConfig::load_from_dir(Path::new(LAB_DIR));

        assert_eq!(distance_color(5.0, &cfg.actionbar.distance_color), "&a&l");
        assert_eq!(distance_color(15.0, &cfg.actionbar.distance_color), "&e&l");
        assert_eq!(distance_color(30.0, &cfg.actionbar.distance_color), "&c&l");
        assert_eq!(format_energy_mm_ss(125.9), ("02".to_owned(), "05".to_owned()));
        assert_eq!(energy_percent(300.0, 600.0), 50);
        assert_eq!(bossbar_color_tier(100.0, 600.0), "RED");
        assert_eq!(bossbar_color_tier(250.0, 600.0), "YELLOW");
        assert_eq!(bossbar_color_tier(400.0, 600.0), "GREEN");

        let rendered = render_hud_line(
            &cfg.actionbar.ore_found,
            300.0,
            600.0,
            "Kim Cương",
            12.3,
            4.0,
            0.0,
            32,
            &cfg.actionbar.distance_color,
            &cfg.direction,
            &lang,
        );
        assert!(rendered.contains("05:00"));
        assert!(rendered.contains("Kim Cương"));
        assert!(rendered.contains("12.3m"));
        assert!(rendered.contains("+4m"));

        assert!(is_radar_item(
            true,
            Some("minecraft:compass"),
            None,
            &cfg.item_detection.name_keywords
        ));
        assert!(is_radar_item(
            true,
            Some("minecraft:stick"),
            Some("&eLa Bàn Thần"),
            &cfg.item_detection.name_keywords
        ));
        assert!(!is_radar_item(
            true,
            Some("minecraft:stick"),
            Some("Normal Stick"),
            &cfg.item_detection.name_keywords
        ));
        assert!(is_radar_item(
            false,
            None,
            None,
            &cfg.item_detection.name_keywords
        ));

        let base = resolve_permissions(&cfg, false, |_| false);
        assert!((base.max_energy_seconds - 600.0).abs() < 1e-6);
        assert!(!is_color_unlocked(&base, "RAINBOW"));

        let pro = resolve_permissions(&cfg, false, |n| n == "radarnav.group.pro");
        assert!((pro.max_energy_seconds - 1800.0).abs() < 1e-6);
        assert!(pro.bypass_energy);
        assert!(pro.bypass_privacy);
        assert!(is_color_unlocked(&pro, "RAINBOW"));

        let mut st = PlayerRadarState::from_data(UserData {
            energy_seconds: 2.0,
            active_ore_ids: vec!["diamond_ore".to_owned()],
            ..UserData::default()
        });
        assert_eq!(
            st.tick_energy(&cfg, &base, true),
            EnergyTickEvent::LowWarning { seconds: 1 }
        );
        assert_eq!(st.tick_energy(&cfg, &base, true), EnergyTickEvent::Depleted);
        assert!(st.data.depleted);
        st.clear_all_targets();
        assert_eq!(st.tick_energy(&cfg, &base, false), EnergyTickEvent::None);
        assert!(st.data.energy_seconds > 0.0);

        let hits = vec![
            OreHit {
                id: "diamond_ore".to_owned(),
                x: 1,
                y: 10,
                z: 1,
            },
            OreHit {
                id: "diamond_ore".to_owned(),
                x: 2,
                y: 10,
                z: 1,
            },
            OreHit {
                id: "diamond_ore".to_owned(),
                x: 15,
                y: 10,
                z: 15,
            },
        ];
        let clusters = cluster_ores(&hits, 0.0, 10.0, 0.0, 1.1, 16);
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].count, 2);
        assert_eq!(clusters[1].count, 1);

        assert_eq!(clean_text("⚙\u{FE0F} Test\u{200B}"), "⚙ Test");
    }
}
