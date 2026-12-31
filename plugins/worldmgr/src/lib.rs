//! `worldmgr` — 1:1 native Rust replacement for `MyWorldsStandalone`.
//!
//! Directly reads and persists `../MyWorldsStandalone/` (`config.yml`, `worlds.yml`,
//! `portals.txt`, `gui.yml`, `messages.yml`, `last_positions.yml`), provides full `/mw`
//! (`/myworlds`, `/world`, `/tpp`) commands + interactive chest GUIs + per-world gameplay rules
//! + portal sign/trigger routing, and exports the `worldmgr.v1` C-ABI service.

pub mod commands;
pub mod config;
pub mod gui;
pub mod permissions;
pub mod portals;
pub mod runtime;
pub mod service;
pub mod state;

use std::path::PathBuf;
use std::sync::Arc;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Key, Load};

use crate::runtime::{apply_world_config_live, start_time_weather_enforcer};
use crate::service::WORLDMGR_SERVICE_V1;
use crate::state::WorldState;

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "worldmgr";

/// Main concurrent plugin handle.
#[derive(Debug)]
pub struct WorldMgr {
    /// Shared thread-safe runtime state.
    pub state: Arc<WorldState>,
}

impl ConcurrentPlugin for WorldMgr {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/worldmgr"));
        let state = WorldState::load_from_data_dir(&data_dir);

        if let Ok(player_key) = load.key("minecraft:player") {
            *state.player_entity_key.write() = player_key;
        } else {
            *state.player_entity_key.write() = Key::NONE;
        }

        permissions::register_permissions(load)?;
        commands::register_commands(load)?;
        runtime::register_events(load)?;
        gui::register_gui_events(load)?;

        service::set_global_state(Arc::clone(&state));
        abi_support::service::provide(&WORLDMGR_SERVICE_V1)?;

        Ok(Self { state })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        register_permission_meta();
        self.state.sync_loaded_worlds();

        // Auto-load any extra worlds marked `loaded: true` in worlds.yml if not already loaded,
        // and apply configured world rules to all loaded worlds.
        let snapshot = self.state.worlds_snapshot();
        for (wname, wcfg) in &snapshot {
            if wcfg.loaded && !self.state.is_world_loaded(wname) {
                let _ = commands::load_world_by_name(&self.state, wname, None);
            }
            if let Some(handle) = self.state.find_loaded_handle(wname) {
                apply_world_config_live(None, handle, wcfg);
            }
        }

        start_time_weather_enforcer(&self.state);

        let worlds_count = self.state.all_world_names().len();
        let portals_count = self.state.portals.read().len();
        let warnings = self.state.warnings.read().clone();
        soulshale_plugin::info!(
            "{PLUGIN_ID} enabled: {} worlds, {} portals from {} ({} warnings)",
            worlds_count,
            portals_count,
            self.state.config_dir.display(),
            warnings.len()
        );
        for w in &warnings {
            soulshale_plugin::warn!("{PLUGIN_ID}: {w}");
        }
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        let tasks: Vec<_> = self.state.tasks.write().drain(..).collect();
        for t in tasks {
            let _ = t.cancel();
        }
        self.state.gui_menus.clear();
        let _ = self.state.save_worlds();
        let _ = self.state.save_portals();
        let _ = self.state.save_last_positions();

        let _ = abi_support::service::withdraw::<service::WorldMgrServiceV1>();
        service::clear_global_state();
        Ok(())
    }
}

soulshale_plugin::export_plugin!(concurrent WorldMgr);


/// Submits permission metadata to `permcore.meta.v1` when available.
pub(crate) fn register_permission_meta() {
    const META: &[(&str, &str, &str, &str, u32)] = &[
        ("myworlds.*", "Toàn quyền quản lý thế giới WorldMgr", "All WorldMgr permissions", "/mw", 2),
        ("myworlds.admin", "Quản trị toàn bộ WorldMgr", "Administer WorldMgr", "/mw", 2),
        ("myworlds.command.*", "Sử dụng mọi lệnh con WorldMgr", "Use all WorldMgr subcommands", "/mw", 2),
        ("myworlds.world.*", "Truy cập mọi thế giới", "Access all worlds", "/mw", 2),
        ("myworlds.portal.*", "Sử dụng và quản lý mọi cổng", "Use and manage all portals", "/mw portal", 2),
        ("myworlds.command.list", "Xem danh sách thế giới", "List worlds", "/mw list", 2),
        ("myworlds.command.info", "Xem thông tin thế giới", "View world info", "/mw info", 2),
        ("myworlds.command.tp", "Dịch chuyển tới thế giới", "Teleport to a world", "/mw tp", 2),
        ("myworlds.command.tp.others", "Dịch chuyển người chơi khác tới thế giới", "Teleport others to a world", "/mw tp", 2),
        ("myworlds.command.spawn", "Về điểm hồi sinh của thế giới", "Teleport to world spawn", "/mw spawn", 2),
        ("myworlds.command.setspawn", "Đặt điểm hồi sinh cho thế giới", "Set world spawn", "/mw setspawn", 2),
        ("myworlds.command.create", "Tạo thế giới mới", "Create a new world", "/mw create", 2),
        ("myworlds.command.load", "Nạp thế giới", "Load a world", "/mw load", 2),
        ("myworlds.command.unload", "Gỡ nạp thế giới", "Unload a world", "/mw unload", 2),
        ("myworlds.command.delete", "Xóa thế giới", "Delete a world", "/mw delete", 2),
        ("myworlds.command.save", "Lưu thế giới", "Save a world", "/mw save", 2),
        ("myworlds.command.gamemode", "Đặt chế độ chơi mặc định cho thế giới", "Set default world gamemode", "/mw gamemode", 2),
        ("myworlds.command.difficulty", "Đặt độ khó cho thế giới", "Set world difficulty", "/mw difficulty", 2),
        ("myworlds.command.pvp", "Bật/tắt PvP cho thế giới", "Toggle world PvP", "/mw pvp", 2),
        ("myworlds.command.weather", "Chỉnh thời tiết thế giới", "Change world weather", "/mw weather", 2),
        ("myworlds.command.time", "Chỉnh thời gian thế giới", "Change world time", "/mw time", 2),
        ("myworlds.command.portal", "Quản lý cổng dịch chuyển giữa thế giới", "Manage world portals", "/mw portal", 2),
        ("myworlds.command.gui", "Mở GUI quản lý thế giới", "Open world manager GUI", "/mw gui", 2),
        ("myworlds.command.reload", "Tải lại cấu hình WorldMgr", "Reload WorldMgr configuration", "/mw reload", 2),
        ("myworlds.command.hunger", "Bật/tắt đói cho thế giới", "Toggle world hunger", "/mw hunger", 2),
        ("myworlds.command.bedrespawn", "Cấu hình hồi sinh bằng giường", "Configure bed respawn mode", "/mw bedrespawn", 2),
        ("myworlds.command.rememberlastpos", "Bật/tắt nhớ vị trí cuối", "Toggle remember last position", "/mw rememberlastpos", 2),
        ("myworlds.command.allowspawn", "Cho phép sinh vật spawn", "Allow entity spawning", "/mw allowspawn", 2),
        ("myworlds.command.denyspawn", "Chặn sinh vật spawn", "Deny entity spawning", "/mw denyspawn", 2),
        ("myworlds.command.spawnloaded", "Giữ chunk spawn luôn nạp", "Toggle keep spawn loaded", "/mw spawnloaded", 2),
        ("myworlds.command.evacuate", "Di tản người chơi khỏi thế giới", "Evacuate players from world", "/mw evacuate", 2),
        ("myworlds.command.rejoin", "Quay lại vị trí cuối trong thế giới", "Rejoin last world position", "/mw rejoin", 2),
        ("myworlds.command.advancements", "Cấu hình thành tựu thế giới", "Configure world advancements", "/mw advancements", 2),
        ("myworlds.command.setautoload", "Bật/tắt tự nạp thế giới", "Toggle world autoload", "/mw setautoload", 2),
        ("myworlds.command.listgenerators", "Xem danh sách bộ sinh thế giới", "List world generators", "/mw listgenerators", 2),
        ("myworlds.portal.create", "Tạo cổng dịch chuyển", "Create a portal", "/mw portal", 2),
        ("myworlds.portal.sign", "Tạo biển hiệu cổng dịch chuyển", "Create a portal sign", "/mw portal", 2),
        ("myworlds.keeplastpos", "Giữ vị trí cuối khi quay lại thế giới", "Keep last position on world return", "/mw", 2),
        ("myworlds.keepinventory", "Giữ vật phẩm khi chết trong thế giới", "Keep inventory on death in world", "/mw", 2),
    ];
    for &(node, desc_vi, desc_en, command, default_val) in META {
        abi_support::perms::register_perm_meta(node, desc_vi, desc_en, command, default_val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{WorldDifficulty, WorldEnvironment, WorldGameMode};
    use crate::gui::{build_portal_list_model, build_world_editor_model, build_world_list_model};
    use std::path::Path;

    #[test]
    fn plugin_id_matches_manifest() {
        assert_eq!(PLUGIN_ID, "worldmgr");
    }

    #[test]
    fn loads_real_lab_myworldsstandalone_configs_cleanly_if_present() {
        let lab_dir = Path::new(r"d:\MC\MC_Soulshale_Test\run\plugins\MyWorldsStandalone");
        if !lab_dir.join("config.yml").is_file() {
            return;
        }
        let state = WorldState::load_from_exact_dir(lab_dir);
        let warnings = state.warnings.read().clone();
        assert!(warnings.is_empty(), "unexpected lab warnings: {warnings:?}");

        let cfg = state.config.read().clone();
        assert_eq!(cfg.teleport_interval, 2000);
        assert_eq!(cfg.time_lock_interval, 20);
        assert!(!cfg.use_world_enter_permissions);

        let worlds = state.worlds.read().clone();
        assert!(worlds.worlds.contains_key("world"));
        assert!(worlds.worlds.contains_key("world_nether"));
        assert!(worlds.worlds.contains_key("world_the_end"));
        let ice = worlds.worlds.get("test_ice").expect("test_ice in lab worlds.yml");
        assert!(!ice.loaded);
        assert_eq!(ice.environment, WorldEnvironment::Normal);
        assert_eq!(ice.gamemode, WorldGameMode::Adventure);
        assert_eq!(ice.difficulty, WorldDifficulty::Peaceful);
        assert!(!ice.pvp);
        assert!(!ice.is_entity_allowed("minecraft:zombie"));

        let gui = state.gui.read().clone();
        let msgs = state.messages.read().clone();
        assert_eq!(gui.world_list.size, 54);
        assert_eq!(gui.world_editor.size, 36);
        assert_eq!(gui.portal_list.size, 54);
        assert!(msgs.prefix.contains("WorldMgr"));

        let worlds_data: Vec<_> = worlds
            .worlds
            .iter()
            .map(|(k, v)| (k.clone(), v.clone(), v.loaded, 0usize))
            .collect();
        let list_menu = build_world_list_model(&gui, &msgs, &worlds_data, 0);
        assert_eq!(list_menu.slot_targets.len(), worlds.worlds.len());

        let editor_menu = build_world_editor_model(&gui, &msgs, "test_ice", ice, false);
        assert_eq!(editor_menu.size, 36);
        assert!(editor_menu.title.contains("test_ice"));

        let portal_menu = build_portal_list_model(&gui, &state.portals_snapshot(), 0);
        assert_eq!(portal_menu.size, 54);
    }

    #[test]
    fn resolves_sibling_myworldsstandalone_directory() {
        let base = std::env::temp_dir().join(format!("worldmgr_resolve_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let sibling = base.join("MyWorldsStandalone");
        let own = base.join("worldmgr");
        std::fs::create_dir_all(&sibling).expect("mkdir sibling");
        std::fs::create_dir_all(&own).expect("mkdir own");
        std::fs::write(sibling.join("config.yml"), "teleportInterval: 1500\n").expect("write cfg");

        let resolved = config::resolve_config_dir(&own);
        assert_eq!(resolved, sibling);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_live_my_worlds_underscore_yaml_format() {
        let sample = r#"
Overworld:
  loaded: true
  keepSpawnLoaded: false
  environment: normal
  chunkGenerator: ''
  gamemode: NONE
  rememberlastplayerpos: false
  pvp: true
  defaultNetherPortal:
    mode: NETHER_LINK
    name: Overworld_nether
  defaultEndPortal:
    mode: END_PLATFORM
    name: Overworld_the_end
  operators: []
  deniedCreatures: []
  hunger: true
  healthRegen: true
  formIce: true
  formSnow: true
  difficulty: NORMAL
  reloadWhenEmpty: false
  bedRespawnMode: ENABLED
  advancementsEnabled: true
  advancementsSilent: false
  playerLimit: -1
  playerDataFolder: ''
Overworld_nether:
  loaded: true
  environment: nether
  difficulty: HARD
  respawn:
    type: WORLD_SPAWN
    world: Overworld
"#;
        let parsed = config::WorldsFile::parse_yaml(sample).expect("parse My_Worlds format");
        let ow = parsed.worlds.get("Overworld").expect("Overworld");
        assert_eq!(ow.environment, WorldEnvironment::Normal);
        assert_eq!(ow.default_nether_portal.as_deref(), Some("Overworld_nether"));
        assert_eq!(ow.default_end_portal.as_deref(), Some("Overworld_the_end"));
        let nether = parsed.worlds.get("Overworld_nether").expect("Overworld_nether");
        assert_eq!(nether.environment, WorldEnvironment::Nether);
        assert_eq!(nether.respawn_world.as_deref(), Some("Overworld"));
    }
}
