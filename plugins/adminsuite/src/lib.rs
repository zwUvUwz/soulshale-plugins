//! `adminsuite` — Unified native Rust admin, essentials, and player-warps plugin
//! inspired by `CMI` + `AxPlayerWarps` in a single Soulshale DLL.
//!
//! Features:
//! - Direct compatibility with sibling `../CMI/cmi.sqlite.db` (56-column `users` table plus
//!  `inventories`, `playtime`, `playtimereward`) and YAML/text configs (`config.yml`, `Kits.yml`,
//!  `Worth.yml`, `Warps.yml`, `Holograms.yml`, `DisabledEnchants.yml`, `Homes.yml`, `Afk.yml`,
//!  `Chat.yml`, `ChatFilter.yml`, `Ranks.yml`, `Schedules.yml`, `CustomText/rules.txt`,
//!  `CustomAlias.yml`).
//! - Integrated `AxPlayerWarps` integration (`src/playerwarps/`): direct reading of sibling
//!  `../AxPlayerWarps/` configs and all 9 Chest GUIs, multi-currency (`Vault`, `PlayerPoints`,
//!  `Level`, `Experience`, custom placeholders), SQLite WAL `playerwarps.db` unified with Server
//!  Warps (`is_server_warp`), and auto-import of legacy CMI `Saves/Warps.yml`.
//! - Upgraded Homes Chest GUI (`src/gui_homes.rs`) + `home_meta` in `adminsuite_ext.db` (never
//!  alters `cmi.sqlite.db`), Kits Chest GUI + Kit Preview (`src/gui_kits.rs`), native
//!  `text_display` Holograms (`src/holograms.rs`), Ranks + Auto-Rankup (`src/ranks.rs`), and
//!  CMI Schedules (`src/schedules.rs`).
//! - Exports BOTH `adminsuite.v1` and `playerwarps.v1` C-ABI services and BOTH `%cmi_*%` and
//!  `%axplayerwarps_*%` placeholders.

pub mod chatcolor;
pub mod commands;
pub mod config;
pub mod error;
pub mod ext_storage;
pub mod gui_homes;
pub mod gui_kits;
pub mod holograms;
pub mod i18n;
pub mod model;
pub mod playerwarps;
pub mod ranks;
pub mod runtime;
pub mod schedules;
pub mod service;
pub mod state;
pub mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, scheduler};

use crate::state::AdminState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "adminsuite";

/// Main concurrent Soulshale plugin struct.
#[derive(Debug)]
pub struct AdminSuite {
    /// Shared concurrent runtime state.
    pub state: Arc<AdminState>,
    afk_task: Mutex<Option<scheduler::TaskId>>,
    schedule_task: Mutex<Option<scheduler::TaskId>>,
    tps_task: Mutex<Option<scheduler::TaskId>>,
}

impl ConcurrentPlugin for AdminSuite {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir = soulshale_plugin::data_dir()
            .unwrap_or_else(|_| PathBuf::from("plugins/adminsuite"));
        let state = Arc::new(
            AdminState::init(data_dir)
                .map_err(|e| Error::msg(format!("{PLUGIN_ID} init failed: {e}")))?,
        );

        commands::register_permissions(load)?;
        {
            let cc_bundle = state.chatcolor.bundle();
            chatcolor::commands::register_permissions(load, &cc_bundle)?;
        }
        commands::register_all(load, &state)?;
        chatcolor::commands::register_commands(load)?;
        chatcolor::placeholders::register(Arc::clone(&state.chatcolor.placeholder_state))?;
        runtime::register_listeners(load)?;
        service::register_all(Arc::clone(&state));
        playerwarps::register_services(Arc::clone(&state.playerwarps));

        Ok(Self {
            state,
            afk_task: Mutex::new(None),
            schedule_task: Mutex::new(None),
            tps_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        commands::register_perm_meta();
        chatcolor::commands::register_perm_meta();
        if let Ok(task_id) = runtime::start_afk_scheduler(Arc::clone(&self.state)) {
            *self.afk_task.lock() = Some(task_id);
        }
        if let Ok(task_id) = self.state.schedules.start_scheduler() {
            *self.schedule_task.lock() = Some(task_id);
        }
        if let Ok(task_id) = commands::suite::start_tps_sampler() {
            *self.tps_task.lock() = Some(task_id);
        }
        self.state.holograms.spawn_all_tracked();

        let user_count = self.state.storage.count_users().unwrap_or(0);
        let warp_count = self
            .state
            .playerwarps
            .storage
            .total_warp_count()
            .unwrap_or(0);
        let cfg = self.state.config.read();
        let cc_custom = self.state.chatcolor.bundle().custom_colors.len();
        let cc_players = self.state.chatcolor.store.player_count();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled (source={}, {} users, {} unified warps, {} kits, {} worth, {} holos, {} ranks, {} schedules, chatcolor_custom={}, chatcolor_players={})",
            self.state.source_dir.display(),
            user_count,
            warp_count,
            cfg.kits.len(),
            cfg.worth.len(),
            self.state.holograms.list().len(),
            self.state.ranks.read().order.len(),
            self.state.schedules.list().len(),
            cc_custom,
            cc_players,
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.afk_task.lock().take() {
            let _ = task_id.cancel();
        }
        if let Some(task_id) = self.schedule_task.lock().take() {
            let _ = task_id.cancel();
        }
        if let Some(task_id) = self.tps_task.lock().take() {
            let _ = task_id.cancel();
        }
        self.state.holograms.despawn_all();
        self.state.homes_gui.clear_all();
        self.state.kits_gui.clear_all();
        self.state.chatcolor.sessions.clear();
        self.state.chatcolor.paused.write().clear();
        self.state.admin_menus.clear();
        self.state.playerwarps.teleports.cancel_all();
        self.state.playerwarps.gui.clear_all();

        let online_keys: Vec<u128> = self.state.sessions.iter().map(|e| *e.key()).collect();
        for key in online_keys {
            let uuid = soulshale_plugin::abi::Uuid::from_u128(key);
            self.state.on_quit(uuid, None);
        }
        chatcolor::placeholders::unregister();
        playerwarps::withdraw_services();
        service::withdraw_all();
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent AdminSuite);

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use abi_support::service::{ServiceHeader, ServiceTable};
    use chrono::NaiveDate;
    use soulshale_plugin::abi::{Bool, StrBuf, Uuid, status};

    use crate::config::{CmiConfigBundle, FilterBlockType};
    use crate::ext_storage::ExtStorage;
    use crate::holograms::{
        HologramDef, HologramManager, build_text_display_snbt, load_holograms_yaml,
    };
    use crate::model::{
        CmiLocation, MuteState, TpaKind, WarpEntry, append_ip, format_duration_ms, format_homes,
        format_uuid, now_ms, parse_duration_ms, parse_homes,
    };
    use crate::playerwarps::config::PluginConfigBundle as PwConfigBundle;
    use crate::playerwarps::model::AccessMode;
    use crate::playerwarps::service::{PLAYERWARPS_SERVICE_V1, PlayerWarpsServiceV1};
    use crate::playerwarps::storage::{NewWarp, WarpStorage};
    use crate::ranks::{PlayerRankContext, RankRegistry, load_ranks_yaml};
    use crate::schedules::{
        DaySpec, PerformOnFrame, ScheduleAction, expand_rand_tokens, load_schedules_yaml,
        tokenize_schedule_commands,
    };
    use crate::service::{ADMINSUITE_SERVICE_V1, AdminSuiteServiceV1, SERVICE_ADMINSUITE_V1};
    use crate::state::AdminState;
    use crate::storage::CmiStorage;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "adminsuite_test_{tag}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn real_lab_cmi_sqlite_and_configs_read_only() {
        let lab_cmi = PathBuf::from(r"d:\MC\MC_Soulshale_Test\run\plugins\CMI");
        let db_path = lab_cmi.join("cmi.sqlite.db");
        if !db_path.is_file() {
            return;
        }

        // Open strictly read-only so real lab DB is never touched.
        let storage = CmiStorage::open_read_only(&db_path).expect("open lab cmi.sqlite.db ro");
        assert!(storage.is_read_only());

        let tables = storage.existing_tables().expect("list tables");
        for required in ["users", "inventories", "playtime", "playtimereward"] {
            assert!(
                tables.iter().any(|t| t == required),
                "missing table {required}: {tables:?}"
            );
        }

        let user_count = storage.count_users().expect("count users");
        assert!(
            user_count >= 41,
            "expected >= 41 real lab user rows, got {user_count}"
        );

        let users = storage.list_users(50).expect("list users");
        assert!(
            users.len() >= 41,
            "expected >= 41 users in first 50 rows, got {}",
            users.len()
        );
        let fdx = users
            .iter()
            .find(|u| u.username == "FDxMinh")
            .expect("FDxMinh user row");
        assert!(
            fdx.total_play_time > 0,
            "expected positive FDxMinh TotalPlayTime, got {}",
            fdx.total_play_time
        );
        let loc = fdx
            .logout_location
            .as_deref()
            .and_then(CmiLocation::parse)
            .expect("FDxMinh LogOutLocation");
        assert!(!loc.world.is_empty());
        assert!(loc.x.is_finite() && loc.y.is_finite() && loc.z.is_finite());

        // Parse real YAML & text configs
        let bundle = CmiConfigBundle::load_from_dir(&lab_cmi);
        assert!(bundle.kits.len() >= 5, "expected real Kits.yml entries");
        let newbie = bundle.find_kit("Newbie").expect("Newbie kit");
        assert_eq!(newbie.delay_secs, 36_000);
        assert!((newbie.money_cost - 100.0).abs() < 0.01);
        assert_eq!(newbie.items.len(), 2);

        assert!(bundle.worth.len() > 150, "expected real Worth.yml entries");
        assert_eq!(bundle.lookup_worth("minecraft:diamond"), Some(44.0));
        assert_eq!(bundle.lookup_worth("BEACON"), Some(1120.66));

        assert_eq!(bundle.rules_pages.len(), 2, "expected 2 pages in rules.txt");
        assert!(bundle.rules_pages[0].iter().any(|l| l.contains("No Griefing")));

        assert_eq!(bundle.homes.default_name, "Home");
        assert!(bundle.homes.gui_use);
        assert_eq!(bundle.homes.groups.get("vip"), Some(&5));
        assert_eq!(bundle.homes.groups.get("newbie"), Some(&2));

        assert!(bundle.chat_filter.deny_rules.len() >= 3);
        assert!(bundle.chat_filter.caps_whitelist.contains("AFK"));

        assert!(bundle.core.mute_deny_private_messages);
        assert!(bundle.core.jail_prevent_damage);
        assert!(bundle.core.jail_whitelisted_cmds.contains("msg"));
        assert!(bundle.core.jail_whitelisted_cmds.contains("reply"));
        assert_eq!(bundle.core.nickname.min_length, 4);
        assert_eq!(bundle.core.nickname.max_length, 16);
        assert!(bundle.core.nickname.blacklist.contains("admin"));
        assert_eq!(bundle.core.warp_min_length, 4);
        assert_eq!(bundle.core.warp_max_length, 16);
    }

    #[test]
    fn merged_playerwarps_real_axplayerwarps_yaml_9_guis_and_abi() {
        // Verify playerwarps.v1 ABI layout alongside adminsuite.v1
        assert_eq!(PlayerWarpsServiceV1::NAME, "playerwarps.v1");
        assert_eq!(PlayerWarpsServiceV1::VERSION, 1);
        assert_eq!(std::mem::offset_of!(PlayerWarpsServiceV1, header), 0);
        assert!(
            PLAYERWARPS_SERVICE_V1
                .header
                .is_compatible(std::mem::size_of::<PlayerWarpsServiceV1>(), 1)
        );

        let lab_pw = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\AxPlayerWarps");
        if !lab_pw.join("config.yml").is_file() {
            return;
        }
        let bundle = PwConfigBundle::load_from_dir(lab_pw).expect("load real AxPlayerWarps");
        assert!(
            bundle.warnings.is_empty(),
            "unexpected AxPlayerWarps warnings: {:?}",
            bundle.warnings
        );
        assert_eq!(bundle.config.teleport_delay_seconds, 3);
        assert!(!bundle.config.categories.is_empty());
        assert!(!bundle.currencies.entries.is_empty());
        // Verify all 9 GUI templates loaded cleanly
        assert!(bundle.guis.warps.rows >= 1);
        assert!(bundle.guis.categories.rows >= 1);
        assert!(bundle.guis.my_warps.rows >= 1);
        assert!(bundle.guis.edit_warp.rows >= 1);
        assert!(bundle.guis.favorites.rows >= 1);
        assert!(bundle.guis.recents.rows >= 1);
        assert!(bundle.guis.rate_warp.rows >= 1);
        assert!(bundle.guis.whitelist.rows >= 1);
        assert!(bundle.guis.blacklist.rows >= 1);
    }

    #[test]
    fn unified_server_and_player_warps_and_cmi_auto_import() {
        let dir = temp_dir("unified_warps");
        // Seed legacy CMI Saves/Warps.yml before AdminState::init
        std::fs::create_dir_all(dir.join("Saves")).unwrap();
        std::fs::write(
            dir.join("Saves").join("Warps.yml"),
            "SpawnMarket:\n  Location: world:10.0:64.0:-5.0:0.0:90.0\n  Creator: Console\n",
        )
        .unwrap();

        let state = AdminState::init(dir.clone()).unwrap();
        // Verify auto-imported as Server Warp
        let imported = state
            .playerwarps
            .storage
            .get_warp_by_name("spawnmarket", false)
            .unwrap()
            .expect("auto-imported CMI warp");
        assert!(imported.is_server_warp);
        assert_eq!(imported.category, "server");
        assert_eq!(imported.world, "world");

        // Idempotent second import does not duplicate
        let again = state
            .playerwarps
            .import_cmi_warps(&state.config.read().warps);
        assert_eq!(again, 0);

        // Create a regular Player Warp alongside the Server Warp
        let pw = state
            .playerwarps
            .storage
            .create_warp(
                &NewWarp {
                    name: "AliceShop".to_owned(),
                    owner_uuid: "11111111-2222-3333-4444-555555555555".to_owned(),
                    owner_name: "Alice".to_owned(),
                    world: "world".to_owned(),
                    x: 50.0,
                    y: 70.0,
                    z: 50.0,
                    yaw: 0.0,
                    pitch: 0.0,
                    currency: "Vault".to_owned(),
                    is_server_warp: false,
                },
                false,
            )
            .unwrap();
        assert!(!pw.is_server_warp);
        assert_eq!(pw.access_mode, AccessMode::Public);
        assert_eq!(state.playerwarps.storage.total_warp_count().unwrap(), 2);

        // Test ALTER TABLE migration on legacy playerwarps.db missing `is_server_warp`
        let legacy_db = dir.join("legacy_pw.db");
        {
            let conn = rusqlite::Connection::open(&legacy_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE warps (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL, name_lower TEXT NOT NULL,
                    owner_uuid TEXT NOT NULL, owner_name TEXT NOT NULL,
                    world TEXT NOT NULL, x REAL NOT NULL, y REAL NOT NULL, z REAL NOT NULL,
                    yaw REAL NOT NULL, pitch REAL NOT NULL,
                    description TEXT NOT NULL DEFAULT '', category TEXT NOT NULL DEFAULT '',
                    icon TEXT NOT NULL DEFAULT '', access_mode TEXT NOT NULL DEFAULT 'public',
                    teleport_price REAL NOT NULL DEFAULT 0.0, currency TEXT NOT NULL DEFAULT '',
                    visits INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL, earned REAL NOT NULL DEFAULT 0.0
                );
                INSERT INTO warps (name, name_lower, owner_uuid, owner_name, world, x, y, z, yaw, pitch, created_at, updated_at)
                VALUES ('OldWarp', 'oldwarp', 'u1', 'OldOwner', 'world', 1, 64, 1, 0, 0, 100, 100);",
            )
            .unwrap();
        }
        let migrated = WarpStorage::open(&legacy_db).unwrap();
        let old = migrated.get_warp_by_name("OldWarp", false).unwrap().unwrap();
        assert!(!old.is_server_warp);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgraded_homes_meta_sync_and_warps_persistence() {
        let dir = temp_dir("homes_meta");
        let state = AdminState::init(dir.clone()).unwrap();
        let u = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        let u_str = format_uuid(u);

        let loc1 = CmiLocation {
            world: "world".to_owned(),
            x: 10.5,
            y: 64.0,
            z: -20.25,
            pitch: 12.0,
            yaw: -90.0,
        };
        let loc2 = CmiLocation {
            world: "world_nether".to_owned(),
            x: 100.0,
            y: 70.0,
            z: 200.0,
            pitch: 0.0,
            yaw: 180.0,
        };

        assert_eq!(state.storage.set_home(&u_str, "Alice", "base", &loc1).unwrap(), 1);
        assert_eq!(state.storage.set_home(&u_str, "Alice", "nether", &loc2).unwrap(), 2);

        // Extended home metadata stored in adminsuite_ext.db (cmi.sqlite.db untouched schema)
        state.ext_storage.set_icon(&u_str, "base", "DIAMOND_BLOCK").unwrap();
        state.ext_storage.set_description(&u_str, "base", "Main survival base").unwrap();
        assert!(state.ext_storage.toggle_favorite(&u_str, "base").unwrap());
        state.ext_storage.record_visit(&u_str, "base").unwrap();
        state.ext_storage.record_visit(&u_str, "base").unwrap();

        let meta = state.ext_storage.get_home(&u_str, "BASE").unwrap().unwrap();
        assert_eq!(meta.icon, "DIAMOND_BLOCK");
        assert_eq!(meta.description, "Main survival base");
        assert!(meta.favorite);
        assert_eq!(meta.visits, 2);

        assert_eq!(state.storage.delete_home(&u_str, "BASE").unwrap(), (true, 1));
        state.ext_storage.delete_home(&u_str, "BASE").unwrap();
        assert!(state.ext_storage.get_home(&u_str, "base").unwrap().is_none());

        // In-memory ExtStorage sanity
        let mem = ExtStorage::in_memory().unwrap();
        assert_eq!(mem.ensure_home(&u_str, "farm").unwrap().icon, "RED_BED");

        // Legacy CMI Warps YAML helper still works
        state
            .set_warp(WarpEntry {
                name: "Shop".to_owned(),
                location: loc1.clone(),
                creator: Some("Alice".to_owned()),
                req_perm: false,
                hidden: false,
            })
            .unwrap();
        assert!(state.get_warp("shop").is_some());
        assert!(state.delete_warp("shop").unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn holograms_yaml_roundtrip_and_text_display_snbt() {
        let dir = temp_dir("holograms");
        let mgr = std::sync::Arc::new(HologramManager::load(&dir));
        let loc = CmiLocation {
            world: "world".to_owned(),
            x: 0.5,
            y: 72.5,
            z: 0.5,
            pitch: 0.0,
            yaw: 0.0,
        };
        mgr.create(HologramDef::new(
            "Welcome",
            loc.clone(),
            vec!["&6Welcome!".to_owned(), "&eOnline: %cmi_server_online%".to_owned()],
        ))
        .unwrap();
        assert_eq!(mgr.add_line("Welcome", "&aEnjoy!".to_owned()).unwrap(), Some(3));
        assert!(mgr.set_line("Welcome", 2, "&bUpdated line".to_owned()).unwrap());
        assert!(mgr.del_line("Welcome", 3).unwrap());

        // Reload from Saves/Holograms.yml
        let reloaded = load_holograms_yaml(&dir.join("Saves").join("Holograms.yml"));
        let h = reloaded.get("welcome").expect("reloaded Welcome hologram");
        assert_eq!(h.lines.len(), 2);
        assert_eq!(h.lines[1], "&bUpdated line");
        assert_eq!(h.location.world, "world");

        let snbt = build_text_display_snbt(&h.lines, &h.billboard);
        assert!(snbt.contains("billboard:\"center\""));
        assert!(snbt.contains("Updated line"));

        assert!(mgr.delete("Welcome").unwrap());
        assert!(mgr.get("Welcome").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_lab_ranks_yml_and_rankup_eligibility() {
        let lab_ranks = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CMI\Settings\Ranks.yml");
        let reg = if lab_ranks.is_file() {
            load_ranks_yaml(lab_ranks)
        } else {
            RankRegistry::default()
        };
        if !lab_ranks.is_file() {
            return;
        }
        assert!(reg.ranks.len() >= 6, "expected real Ranks.yml entries");
        let def = reg.default_rank().expect("Newbie default rank");
        assert_eq!(def.name, "Newbie");
        let nexts = reg.next_ranks_for(Some("Newbie"));
        assert_eq!(nexts.len(), 2);

        // Insufficient money/playtime/perm -> not eligible
        let poor_ctx = PlayerRankContext {
            current_rank: Some("Newbie".to_owned()),
            playtime_secs: 100,
            balance: 10.0,
            xp_levels: 0,
            votes: 0,
            permissions: Vec::new(),
        };
        let c1 = reg.check_eligibility(&poor_ctx, "Branch1", |_| false).unwrap();
        assert!(!c1.eligible);
        assert!(c1.missing.iter().any(|m| m.contains("Money")));
        assert!(c1.missing.iter().any(|m| m.contains("PlayTime")));
        assert!(c1.missing.iter().any(|m| m.contains("Permission")));

        // Meeting all Branch1 requirements -> eligible
        let rich_ctx = PlayerRankContext {
            current_rank: Some("Newbie".to_owned()),
            playtime_secs: 4_000,
            balance: 500.0,
            xp_levels: 50,
            votes: 10,
            permissions: vec!["adminsuite.command.fly".to_owned()],
        };
        let c2 = reg.check_eligibility(&rich_ctx, "Branch1", |_| false).unwrap();
        assert!(c2.eligible, "expected eligible, missing: {:?}", c2.missing);
    }

    #[test]
    fn real_lab_schedules_yml_perform_on_and_command_tokenizer() {
        let lab_sched = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\CMI\Settings\Schedules.yml");
        if lab_sched.is_file() {
            let map = load_schedules_yaml(lab_sched);
            assert!(map.contains_key("givediamonds"));
            assert!(map.contains_key("stopserver"));
            assert!(map.contains_key("allinonejustexample"));
            assert!(map.contains_key("announcer"));

            let all_in_one = &map["allinonejustexample"];
            assert_eq!(all_in_one.delay_secs, 600);
            assert_eq!(all_in_one.min_players, Some(3));
            assert_eq!(all_in_one.max_players, Some(10));
            assert_eq!(all_in_one.perform_on.len(), 4);

            let ann = &map["announcer"];
            assert!(ann.randomize);
            assert_eq!(ann.commands.len(), 4);
        }

        // PerformOn calendar matching: FirstMonthDay Tuesday at 12:30:00
        let frame = PerformOnFrame {
            month: Some(12),
            day: None,
            first_month_day: Some(1), // Tuesday (Mon=0, Tue=1)
            last_month_day: None,
            hour: Some(12),
            minute: Some(30),
            second: Some(0),
        };
        // 2026-12-01 is a Tuesday
        let hit = NaiveDate::from_ymd_opt(2026, 12, 1)
            .unwrap()
            .and_hms_opt(12, 30, 0)
            .unwrap();
        let miss = NaiveDate::from_ymd_opt(2026, 12, 8)
            .unwrap()
            .and_hms_opt(12, 30, 0)
            .unwrap();
        assert!(frame.matches(&hit));
        assert!(!frame.matches(&miss));

        // Weekday match
        let mon_frame = PerformOnFrame {
            day: Some(DaySpec::Weekday(0)),
            hour: Some(18),
            ..PerformOnFrame::default()
        };
        let mon_18 = NaiveDate::from_ymd_opt(2026, 12, 7)
            .unwrap()
            .and_hms_opt(18, 0, 0)
            .unwrap();
        assert!(mon_frame.matches(&mon_18));

        // Specialized command tokenizer + ;; splitting + %rand/a-b%
        let actions = tokenize_schedule_commands(&[
            "broadcast! Hello;;delay! 5;;actionbar! &eCountdown".to_owned(),
            "msg! Alice Hi there".to_owned(),
            "kickall! Restarting".to_owned(),
            "cmi give [randomPlayer] diamond %rand/1-5%".to_owned(),
        ]);
        assert_eq!(actions.len(), 6);
        assert_eq!(actions[0], ScheduleAction::Broadcast("Hello".to_owned()));
        assert_eq!(actions[1], ScheduleAction::Delay(5));
        assert_eq!(actions[2], ScheduleAction::ActionBar("&eCountdown".to_owned()));
        assert_eq!(
            actions[3],
            ScheduleAction::Msg("Alice".to_owned(), "Hi there".to_owned())
        );
        assert_eq!(actions[4], ScheduleAction::KickAll("Restarting".to_owned()));

        let rolled = expand_rand_tokens("give Steve diamond %rand/1-5%", 42);
        let n: i64 = rolled.split_whitespace().last().unwrap().parse().unwrap();
        assert!((1..=5).contains(&n));
    }

    #[test]
    fn moderation_bans_mutes_jails_warnings_and_ignores() {
        let dir = temp_dir("moderation");
        let state = AdminState::init(dir.clone()).unwrap();
        let u = Uuid::from_u128(0xAAAA_BBBB_CCCC_DDDD_0000_1111_2222_3333);
        let u_str = format_uuid(u);
        let now = now_ms();

        let _ = state.on_join(u, "Bob", Some("127.0.0.1")).unwrap();
        assert!(state.check_ban_on_login(u, "Bob", now).is_none());

        state
            .storage
            .set_ban(&u_str, "Bob", now + 60_000, now, "Admin", "Griefing")
            .unwrap();
        assert!(state.check_ban_on_login(u, "Bob", now + 10_000).is_some());
        assert!(state.check_ban_on_login(u, "Bob", now + 120_000).is_none());

        state
            .storage
            .set_ban(&u_str, "Bob", 0, now, "Admin", "Hacking")
            .unwrap();
        assert!(state.check_ban_on_login(u, "Bob", now + 999_999_999).is_some());
        assert!(state.storage.clear_ban(&u_str).unwrap());
        assert!(state.check_ban_on_login(u, "Bob", now).is_none());

        state
            .set_mute(
                u,
                "Bob",
                Some(MuteState {
                    until_ms: now + 30_000,
                    reason: "Spam".to_owned(),
                }),
            )
            .unwrap();
        assert!(state.sessions.get(&u.to_u128()).unwrap().is_muted(now + 5_000));
        assert!(!state.sessions.get(&u.to_u128()).unwrap().is_muted(now + 60_000));
        state.set_mute(u, "Bob", None).unwrap();
        assert!(!state.sessions.get(&u.to_u128()).unwrap().is_muted(now));

        state
            .set_jail(u, "Bob", Some("cell1"), Some(now + 60_000), Some("Rule 1"))
            .unwrap();
        assert!(state.sessions.get(&u.to_u128()).unwrap().is_jailed(now + 10_000));
        state.set_jail(u, "Bob", None, None, None).unwrap();
        assert!(!state.sessions.get(&u.to_u128()).unwrap().is_jailed(now));

        assert_eq!(state.storage.add_warning(&u_str, "Bob", "Mod", "Warning 1", now).unwrap(), 1);
        assert_eq!(state.storage.add_warning(&u_str, "Bob", "Mod", "Warning 2", now).unwrap(), 2);
        state.storage.send_mail(&u_str, "Bob", "Alice", "Hello offline!", now).unwrap();
        let rec = state.storage.get_user_by_uuid(&u_str).unwrap().unwrap();
        assert_eq!(rec.mail_list().len(), 1);
        assert_eq!(rec.mail_list()[0].message, "Hello offline!");
        assert_eq!(state.storage.clear_mail(&u_str).unwrap(), 1);

        let other = Uuid::from_u128(0x9999);
        let (added, list) = state.storage.toggle_ignore(&u_str, &format_uuid(other)).unwrap();
        assert!(added);
        state.sessions.get_mut(&u.to_u128()).unwrap().ignores = list;
        assert!(state.is_ignoring(u, other));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tpa_playtime_kits_afk_and_placeholders() {
        let dir = temp_dir("tpa_playtime");
        let state = AdminState::init(dir.clone()).unwrap();
        let a = Uuid::from_u128(0x1);
        let b = Uuid::from_u128(0x2);
        let now = now_ms();

        let _ = state.on_join(a, "Alpha", Some("10.0.0.1")).unwrap();
        let _ = state.on_join(b, "Beta", Some("10.0.0.2")).unwrap();

        state.create_tpa(a, "Alpha", b, TpaKind::ToTarget);
        let taken = state.take_tpa(b, now + 5_000).expect("valid tpa");
        assert_eq!(taken.sender.to_u128(), a.to_u128());
        assert_eq!(taken.kind, TpaKind::ToTarget);
        assert!(state.take_tpa(b, now + 5_000).is_none());

        state.create_tpa(a, "Alpha", b, TpaKind::Here);
        assert_eq!(state.cancel_tpa_by_sender(a).map(|u| u.to_u128()), Some(b.to_u128()));

        state
            .storage
            .record_kit_claim(&format_uuid(a), "Alpha", "Newbie", now)
            .unwrap();
        let rec_a = state.storage.get_user_by_uuid(&format_uuid(a)).unwrap().unwrap();
        assert_eq!(rec_a.kit_cooldowns().get("newbie"), Some(&now));

        state.set_nickname(a, Some("&bCaptain"));
        assert_eq!(
            state.resolve_placeholder(Some(a), "user_nickname").as_deref(),
            Some("&bCaptain")
        );
        assert!(state.toggle_afk(a));
        assert_eq!(
            state.resolve_placeholder(Some(a), "user_is_afk").as_deref(),
            Some("true")
        );
        state.set_vanish(a, true);
        assert_eq!(
            state.resolve_placeholder(Some(a), "user_is_vanished").as_deref(),
            Some("true")
        );

        let loc = CmiLocation {
            world: "world".to_owned(),
            x: 1.0,
            y: 65.0,
            z: 2.0,
            pitch: 0.0,
            yaw: 0.0,
        };
        state.on_quit(a, Some(&loc));
        let after_quit = state.storage.get_user_by_uuid(&format_uuid(a)).unwrap().unwrap();
        assert!(after_quit.last_logoff_time > 0);
        assert!(after_quit.logout_location.as_deref().unwrap().starts_with("world:"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_filter_advertising_swearing_and_caps() {
        let dir = temp_dir("chatfilter");
        std::fs::create_dir_all(dir.join("Settings")).unwrap();
        std::fs::write(
            dir.join("Settings").join("ChatFilter.yml"),
            r#"
ChatFilter:
  Enabled: true
  Deny:
    ipBlock:
      Enabled: true
      Group: Advertising
      InformConsole: true
      Regex:
      - 'evilserver\.com'
      ReplaceWith: ''
      BlockType: others
      includePrivateMessages: true
      msgToStaff: '&c[playerName] advertised: [message]'
    swear:
      Enabled: true
      Group: Swearing
      InformConsole: true
      Regex:
      - '\bbadword\b'
      ReplaceWith: 'nice'
      BlockType: none
      includePrivateMessages: true
  WhiteList:
  - 'google\.com'
  Caps:
    Filter: true
    IgnoreUnder: 6
    Percentage: 50
    LowerCase: true
    CancelEvent: false
    WhiteList:
    - AFK
"#,
        )
        .unwrap();

        let bundle = CmiConfigBundle::load_from_dir(&dir);
        let cf = &bundle.chat_filter;
        assert!(cf.enabled);

        let adv = cf.evaluate("Player1", "join evilserver.com now", false, false, false);
        assert_eq!(adv.block_type, FilterBlockType::Others);
        assert_eq!(adv.staff_alerts.len(), 1);

        let swear = cf.evaluate("Player1", "you are a badword", false, false, false);
        assert_eq!(swear.block_type, FilterBlockType::None);
        assert_eq!(swear.message, "you are a nice");

        let caps = cf.evaluate("Player1", "HELLO EVERYONE HERE", false, false, false);
        assert_eq!(caps.message, "hello everyone here");

        let bypassed = cf.evaluate("Admin", "HELLO EVILSERVER.COM", false, true, true);
        assert_eq!(bypassed.block_type, FilterBlockType::None);
        assert_eq!(bypassed.message, "HELLO EVILSERVER.COM");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duration_homes_ip_helpers_and_abi_service_layout() {
        assert_eq!(parse_duration_ms("30s"), Some(30_000));
        assert_eq!(parse_duration_ms("2h30m"), Some(9_000_000));
        assert_eq!(parse_duration_ms("perm"), Some(0));
        assert_eq!(parse_duration_ms("invalid"), None);
        assert_eq!(format_duration_ms(9_000_000), "2h 30m");
        assert_eq!(format_duration_ms(0), "permanent");

        let ips = append_ip(Some("1.1.1.1;2.2.2.2"), "3.3.3.3");
        assert_eq!(ips, "3.3.3.3;1.1.1.1;2.2.2.2");

        let mut map = std::collections::BTreeMap::new();
        map.insert(
            "Home".to_owned(),
            CmiLocation::parse("world:1.5:64.0:-3.25:0.0:90.0").unwrap(),
        );
        let serialized = format_homes(&map);
        let parsed = parse_homes(Some(&serialized));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed.get("Home").unwrap().world, "world");

        // Legacy JSON string-map format
        let legacy_json = r#"{"Home":"world:10.0:64.0:-5.0:0.0:90.0"}"#;
        let parsed_legacy_json = parse_homes(Some(legacy_json));
        assert_eq!(parsed_legacy_json.len(), 1);
        assert_eq!(parsed_legacy_json.get("Home").unwrap().world, "world");
        assert!((parsed_legacy_json.get("Home").unwrap().x - 10.0).abs() < 0.01);

        // Live production CMI 9.8.x SQLite JSON array format (with optional extra metadata entries)
        let array_json = r#"{"nha":["Overworld:170.94:80.0:151.43:-106.77:15.11"],"Home":["Overworld:328.5:80.59:49.5:152.38:73.33","b"],"farm":["Overworld_nether:63.46:9.0:168.89:58.24:2.77","p",1,"IRON_INGOT"]}"#;
        let parsed_array_json = parse_homes(Some(array_json));
        assert_eq!(parsed_array_json.len(), 3);
        let nha = parsed_array_json.get("nha").expect("nha home");
        assert_eq!(nha.world, "Overworld");
        assert!((nha.x - 170.94).abs() < 0.01);
        let home = parsed_array_json.get("Home").expect("Home bed home");
        assert_eq!(home.world, "Overworld");
        assert!((home.y - 80.59).abs() < 0.01);
        let farm = parsed_array_json.get("farm").expect("farm home");
        assert_eq!(farm.world, "Overworld_nether");

        // Verify adminsuite.v1 C-ABI service layout & header invariants
        assert_eq!(AdminSuiteServiceV1::NAME, SERVICE_ADMINSUITE_V1);
        assert_eq!(AdminSuiteServiceV1::VERSION, 1);
        assert_eq!(std::mem::offset_of!(AdminSuiteServiceV1, header), 0);
        assert!(ADMINSUITE_SERVICE_V1.header.is_compatible(
            std::mem::size_of::<AdminSuiteServiceV1>(),
            1
        ));
        assert_eq!(
            ADMINSUITE_SERVICE_V1.header,
            ServiceHeader::for_table::<AdminSuiteServiceV1>(1)
        );

        let mut out_bool: Bool = 0;
        let st = (ADMINSUITE_SERVICE_V1.is_afk)(Uuid::from_u128(1), &raw mut out_bool);
        assert_eq!(st, status::DISABLED);
        let mut buf = StrBuf {
            ptr: std::ptr::null_mut(),
            cap: 0,
            len: 0,
        };
        // SAFETY: `buf` is a valid StrBuf struct; function checks state before touching buffer.
        let st2 = unsafe { (ADMINSUITE_SERVICE_V1.get_nickname)(Uuid::from_u128(1), &raw mut buf) };
        assert_eq!(st2, status::DISABLED);
    }

    #[test]
    fn playerwarps_economy_rejects_nan_and_negative_and_refund_earned_works() {
        let cur = crate::playerwarps::config::CurrenciesConfig::default();
        assert!(!crate::playerwarps::economy::has_balance(None, &cur, Uuid::from_u128(1), "Vault", f64::NAN));
        assert!(!crate::playerwarps::economy::has_balance(None, &cur, Uuid::from_u128(1), "Vault", f64::INFINITY));
        assert!(!crate::playerwarps::economy::has_balance(None, &cur, Uuid::from_u128(1), "Vault", -10.0));
        assert_eq!(
            crate::playerwarps::economy::withdraw(None, &cur, Uuid::from_u128(1), "Vault", f64::NAN),
            crate::playerwarps::economy::ChargeOutcome::InsufficientFunds
        );
        assert_eq!(
            crate::playerwarps::economy::deposit(&cur, Uuid::from_u128(1), "Alice", "Vault", -5.0),
            crate::playerwarps::economy::ChargeOutcome::InsufficientFunds
        );

        let st = WarpStorage::in_memory().unwrap();
        let w = st
            .create_warp(
                &NewWarp {
                    name: "BankTest".to_owned(),
                    owner_uuid: "00000000-0000-0000-0000-000000000001".to_owned(),
                    owner_name: "Alice".to_owned(),
                    world: "world".to_owned(),
                    x: 0.0,
                    y: 64.0,
                    z: 0.0,
                    yaw: 0.0,
                    pitch: 0.0,
                    currency: "Vault".to_owned(),
                    is_server_warp: false,
                },
                false,
            )
            .unwrap();
        st.record_visit(w.id, "00000000-0000-0000-0000-000000000002", 250.0)
            .unwrap();
        let withdrawn = st.withdraw_earned(w.id).unwrap();
        assert!((withdrawn - 250.0).abs() < 1e-6);
        assert!((st.get_warp_by_id(w.id).unwrap().unwrap().earned).abs() < 1e-6);
        st.refund_earned(w.id, withdrawn).unwrap();
        assert!((st.get_warp_by_id(w.id).unwrap().unwrap().earned - 250.0).abs() < 1e-6);
    }
}
