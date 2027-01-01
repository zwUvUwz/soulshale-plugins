//! Commands (`/mw`, `/worldmgr`, `/world`, `/tpp`) with Integrated `MyWorldsStandalone` parity.

use std::fs;
use std::sync::Arc;

use soulshale_plugin::abi::{Location, Uuid, Vec3};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    ArgType, Command, Concurrent, Invocation, Load, Owner, Player, Sender, SuggestRequest, World,
    scheduler,
};

use crate::WorldMgr;
use crate::config::{
    BedRespawnMode, SavedLocation, WeatherSetting, WorldConfig, WorldDifficulty, WorldEnvironment,
    WorldGameMode, normalize_entity_name, parse_formatted_text, parse_time_value,
};
use crate::gui::{GuiView, open_view};
use crate::permissions::{
    PERM_ADMIN, PERM_CMD_ADVANCEMENTS, PERM_CMD_ALLOWSPAWN, PERM_CMD_BEDRESPAWN, PERM_CMD_CREATE,
    PERM_CMD_DELETE, PERM_CMD_DENYSPAWN, PERM_CMD_DIFFICULTY, PERM_CMD_EVACUATE,
    PERM_CMD_GAMEMODE, PERM_CMD_GUI, PERM_CMD_HUNGER, PERM_CMD_INFO, PERM_CMD_LIST,
    PERM_CMD_LISTGENERATORS, PERM_CMD_LOAD, PERM_CMD_PORTAL, PERM_CMD_PVP, PERM_CMD_REJOIN,
    PERM_CMD_RELOAD, PERM_CMD_REMEMBERLASTPOS, PERM_CMD_SAVE, PERM_CMD_SETAUTOLOAD,
    PERM_CMD_SETSPAWN, PERM_CMD_SPAWN, PERM_CMD_SPAWNLOADED, PERM_CMD_TIME, PERM_CMD_TP,
    PERM_CMD_TP_OTHERS, PERM_CMD_UNLOAD, PERM_CMD_WEATHER, PERM_KEEP_LAST_POS, PERM_PORTAL_CREATE,
    player_has_permission, sender_has_permission, world_perm,
};
use crate::portals::PortalEntry;
use crate::runtime::apply_world_config_live;
use crate::state::WorldState;

/// Registers `/wm`, `/worldmgr`, `/world`, and `/tpp` command trees.
pub fn register_commands(load: &mut Load<WorldMgr, Concurrent>) -> Result<()> {
    for alias in ["wm", "worldmgr", "world"] {
        load.command(build_mw_tree(alias))?;
    }
    load.command(build_tpp_tree())?;
    Ok(())
}

fn suggest_worlds(plugin: &WorldMgr, req: &SuggestRequest<'_>) -> Result<Vec<String>> {
    let prefix = req.remaining().to_ascii_lowercase();
    Ok(plugin
        .state
        .all_world_names()
        .into_iter()
        .filter(|w| w.to_ascii_lowercase().starts_with(&prefix))
        .collect())
}

fn suggest_portals(plugin: &WorldMgr, req: &SuggestRequest<'_>) -> Result<Vec<String>> {
    let prefix = req.remaining().to_ascii_lowercase();
    Ok(plugin
        .state
        .portals_snapshot()
        .into_iter()
        .map(|p| p.name)
        .filter(|p| p.to_ascii_lowercase().starts_with(&prefix))
        .collect())
}

fn suggest_online_players(_plugin: &WorldMgr, req: &SuggestRequest<'_>) -> Result<Vec<String>> {
    let prefix = req.remaining().to_ascii_lowercase();
    let mut out: Vec<String> = Player::positions()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|pos| Player::new(pos.player).name().ok())
        .filter(|n| n.to_ascii_lowercase().starts_with(&prefix))
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(out)
}

fn suggest_targets(plugin: &WorldMgr, req: &SuggestRequest<'_>) -> Result<Vec<String>> {
    let prefix = req.remaining().to_ascii_lowercase();
    let mut out = plugin.state.all_world_names();
    for p in plugin.state.portals_snapshot() {
        if !out.iter().any(|w| w.eq_ignore_ascii_case(&p.name)) {
            out.push(p.name);
        }
    }
    out.retain(|item| item.to_ascii_lowercase().starts_with(&prefix));
    out.sort();
    Ok(out)
}

fn suggest_static(
    plugin_req: &SuggestRequest<'_>,
    items: &[&str],
) -> Result<Vec<String>> {
    let prefix = plugin_req.remaining().to_ascii_lowercase();
    Ok(items
        .iter()
        .filter(|s| s.to_ascii_lowercase().starts_with(&prefix))
        .map(|s| (*s).to_owned())
        .collect())
}

fn build_tpp_tree() -> Command<WorldMgr, Concurrent> {
    Command::<WorldMgr, Concurrent>::literal("tpp")
        .then(
            Command::argument("target", ArgType::Word)
                .suggests(|p, _, req| suggest_targets(p, req))
                .executes(|plugin, _ctx, inv| cmd_tp(plugin, inv, false))
                .then(
                    Command::argument("player", ArgType::Word)
                        .executes(|plugin, _ctx, inv| cmd_tp(plugin, inv, true)),
                ),
        )
        .executes(|plugin, _ctx, inv| {
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("general.usage", &[("usage", "/tpp <world|portal> [player]")]);
            let _ = inv.reply(&msg);
            Ok(0)
        })
}

fn build_mw_tree(root: &str) -> Command<WorldMgr, Concurrent> {
    Command::<WorldMgr, Concurrent>::literal(root)
        .executes(|plugin, ctx, inv| {
            if let Sender::Player(uuid) = inv.sender() {
                if !check_perm(plugin, inv, PERM_CMD_GUI) {
                    return Ok(0);
                }
                open_view(&plugin.state, ctx, uuid, GuiView::WorldList { page: 0 })?;
                Ok(1)
            } else {
                cmd_list(plugin, inv)
            }
        })
        // /mw list
        .then(Command::literal("list").executes(|plugin, _ctx, inv| cmd_list(plugin, inv)))
        // /mw info [world] (alias: i)
        .then(build_info_branch("info"))
        .then(build_info_branch("i"))
        // /mw tp <world> [player]
        .then(
            Command::literal("tp").then(
                Command::argument("target", ArgType::Word)
                    .suggests(|p, _, req| suggest_targets(p, req))
                    .executes(|plugin, _ctx, inv| cmd_tp(plugin, inv, false))
                    .then(
                        Command::argument("player", ArgType::Word)
                            .suggests(|p, _, req| suggest_online_players(p, req))
                            .executes(|plugin, _ctx, inv| cmd_tp(plugin, inv, true)),
                    ),
            ),
        )
        // /mw spawn [world]
        .then(
            Command::literal("spawn")
                .executes(|plugin, _ctx, inv| cmd_spawn(plugin, inv, None))
                .then(
                    Command::argument("world", ArgType::Word)
                        .suggests(|p, _, req| suggest_worlds(p, req))
                        .executes(|plugin, _ctx, inv| {
                            let w = inv.string("world").map(str::to_owned);
                            cmd_spawn(plugin, inv, w)
                        }),
                ),
        )
        // /mw setspawn
        .then(Command::literal("setspawn").executes(|plugin, ctx, inv| cmd_setspawn(plugin, ctx, inv)))
        // /mw create <name> [env] [generator] [seed]
        .then(
            Command::literal("create").then(
                Command::argument("name", ArgType::Word)
                    .executes(|plugin, _ctx, inv| cmd_create(plugin, inv))
                    .then(
                        Command::argument("env", ArgType::Word)
                            .suggests(|_, _, req| suggest_static(req, &["NORMAL", "NETHER", "THE_END"]))
                            .executes(|plugin, _ctx, inv| cmd_create(plugin, inv))
                            .then(
                                Command::argument("generator", ArgType::Word)
                                    .suggests(|_, _, req| suggest_static(req, &["normal", "flat", "void", "amplified", "large_biomes"]))
                                    .executes(|plugin, _ctx, inv| cmd_create(plugin, inv))
                                    .then(
                                        Command::argument("seed", ArgType::Long { min: None, max: None })
                                            .executes(|plugin, _ctx, inv| cmd_create(plugin, inv)),
                                    ),
                            ),
                    ),
            ),
        )
        // /mw load <world>
        .then(
            Command::literal("load").then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| cmd_load(plugin, inv)),
            ),
        )
        // /mw unload <world>
        .then(
            Command::literal("unload").then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| cmd_unload(plugin, inv)),
            ),
        )
        // /mw delete <world>
        .then(
            Command::literal("delete").then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| cmd_delete(plugin, inv)),
            ),
        )
        // /mw save [world|all]
        .then(
            Command::literal("save")
                .executes(|plugin, _ctx, inv| cmd_save(plugin, inv, None))
                .then(
                    Command::argument("world", ArgType::Word)
                        .suggests(|p, _, req| {
                            let mut s = suggest_worlds(p, req)?;
                            if "all".starts_with(&req.remaining().to_ascii_lowercase()) {
                                s.insert(0, "all".to_owned());
                            }
                            Ok(s)
                        })
                        .executes(|plugin, _ctx, inv| {
                            let w = inv.string("world").map(str::to_owned);
                            cmd_save(plugin, inv, w)
                        }),
                ),
        )
        // /mw gamemode <mode> [world] (alias: gm)
        .then(build_gamemode_branch("gamemode"))
        .then(build_gamemode_branch("gm"))
        // /mw difficulty <diff> [world] (alias: diff)
        .then(build_difficulty_branch("difficulty"))
        .then(build_difficulty_branch("diff"))
        // /mw pvp <on|off> [world] (alias: togglepvp)
        .then(build_pvp_branch("pvp"))
        .then(build_pvp_branch("togglepvp"))
        // /mw weather [always] <clear|rain|thunder> [world]
        .then(
            Command::literal("weather")
                .then(
                    Command::literal("always").then(
                        Command::argument("weather", ArgType::Word)
                            .suggests(|_, _, req| suggest_static(req, &["clear", "rain", "thunder"]))
                            .executes(|plugin, _ctx, inv| cmd_weather(plugin, inv, None, true))
                            .then(
                                Command::argument("world", ArgType::Word)
                                    .suggests(|p, _, req| suggest_worlds(p, req))
                                    .executes(|plugin, _ctx, inv| {
                                        let w = inv.string("world").map(str::to_owned);
                                        cmd_weather(plugin, inv, w, true)
                                    }),
                            ),
                    ),
                )
                .then(
                    Command::argument("weather", ArgType::Word)
                        .suggests(|_, _, req| suggest_static(req, &["clear", "rain", "thunder", "always"]))
                        .executes(|plugin, _ctx, inv| cmd_weather(plugin, inv, None, false))
                        .then(
                            Command::argument("world", ArgType::Word)
                                .suggests(|p, _, req| suggest_worlds(p, req))
                                .executes(|plugin, _ctx, inv| {
                                    let w = inv.string("world").map(str::to_owned);
                                    cmd_weather(plugin, inv, w, false)
                                }),
                        ),
                ),
        )
        // /mw time <value|lock|always|unlock> [world]
        .then(
            Command::literal("time")
                .then(
                    Command::literal("unlock")
                        .executes(|plugin, _ctx, inv| cmd_time_unlock(plugin, inv, None))
                        .then(
                            Command::argument("world", ArgType::Word)
                                .suggests(|p, _, req| suggest_worlds(p, req))
                                .executes(|plugin, _ctx, inv| {
                                    let w = inv.string("world").map(str::to_owned);
                                    cmd_time_unlock(plugin, inv, w)
                                }),
                        ),
                )
                .then(build_time_lock_branch("lock"))
                .then(build_time_lock_branch("always"))
                .then(
                    Command::argument("value", ArgType::Word)
                        .suggests(|_, _, req| suggest_static(req, &["day", "noon", "sunset", "night", "midnight", "sunrise", "lock", "always", "unlock"]))
                        .executes(|plugin, _ctx, inv| cmd_time(plugin, inv, None, false))
                        .then(
                            Command::argument("world", ArgType::Word)
                                .suggests(|p, _, req| suggest_worlds(p, req))
                                .executes(|plugin, _ctx, inv| {
                                    let w = inv.string("world").map(str::to_owned);
                                    cmd_time(plugin, inv, w, false)
                                }),
                        ),
                ),
        )
        // Additional My_Worlds commands
        .then(build_bool_toggle_branch("hunger", PERM_CMD_HUNGER, WorldBoolProp::Hunger))
        .then(build_bool_toggle_branch("sethunger", PERM_CMD_HUNGER, WorldBoolProp::Hunger))
        .then(build_bool_toggle_branch("rememberlastpos", PERM_CMD_REMEMBERLASTPOS, WorldBoolProp::RememberLastPos))
        .then(build_bool_toggle_branch("spawnloaded", PERM_CMD_SPAWNLOADED, WorldBoolProp::KeepSpawnLoaded))
        .then(build_bool_toggle_branch("keepspawnloaded", PERM_CMD_SPAWNLOADED, WorldBoolProp::KeepSpawnLoaded))
        .then(build_bool_toggle_branch("setautoload", PERM_CMD_SETAUTOLOAD, WorldBoolProp::AutoLoad))
        .then(build_bedrespawn_branch("bedrespawn"))
        .then(build_bedrespawn_branch("respawnbed"))
        .then(build_bedrespawn_branch("bedspawn"))
        .then(build_bedrespawn_branch("forcedrespawn"))
        .then(build_bedrespawn_branch("togglerespawn"))
        .then(build_spawn_rule_branch("allowspawn", true))
        .then(build_spawn_rule_branch("denyspawn", false))
        .then(build_set_portal_shortcut("setnetherportal", "nether"))
        .then(build_set_portal_shortcut("setendportal", "end"))
        .then(build_evacuate_branch("evacuate"))
        .then(build_evacuate_branch("evac"))
        .then(Command::literal("listgenerators").executes(|plugin, _ctx, inv| cmd_list_generators(plugin, inv)))
        .then(Command::literal("generators").executes(|plugin, _ctx, inv| cmd_list_generators(plugin, inv)))
        .then(Command::literal("gen").executes(|plugin, _ctx, inv| cmd_list_generators(plugin, inv)))
        .then(Command::literal("listgen").executes(|plugin, _ctx, inv| cmd_list_generators(plugin, inv)))
        .then(
            Command::literal("rejoin")
                .executes(|plugin, _ctx, inv| cmd_rejoin(plugin, inv, None))
                .then(
                    Command::argument("world", ArgType::Word)
                        .suggests(|p, _, req| suggest_worlds(p, req))
                        .executes(|plugin, _ctx, inv| {
                            let w = inv.string("world").map(str::to_owned);
                            cmd_rejoin(plugin, inv, w)
                        }),
                ),
        )
        .then(
            Command::literal("advancements").then(
                Command::argument("mode", ArgType::Word)
                    .suggests(|_, _, req| suggest_static(req, &["enable", "disable", "silent"]))
                    .executes(|plugin, _ctx, inv| cmd_advancements(plugin, inv, None))
                    .then(
                        Command::argument("world", ArgType::Word)
                            .suggests(|p, _, req| suggest_worlds(p, req))
                            .executes(|plugin, _ctx, inv| {
                                let w = inv.string("world").map(str::to_owned);
                                cmd_advancements(plugin, inv, w)
                            }),
                    ),
            ),
        )
        // /mw portal <list|set|del|link> ...
        .then(
            Command::literal("portal")
                .then(Command::literal("list").executes(|plugin, _ctx, inv| cmd_portal_list(plugin, inv)))
                .then(
                    Command::literal("set").then(
                        Command::argument("name", ArgType::Word)
                            .executes(|plugin, ctx, inv| cmd_portal_set(plugin, ctx, inv, None))
                            .then(
                                Command::argument("target", ArgType::Word)
                                    .suggests(|p, _, req| suggest_targets(p, req))
                                    .executes(|plugin, ctx, inv| {
                                        let t = inv.string("target").map(str::to_owned);
                                        cmd_portal_set(plugin, ctx, inv, t)
                                    }),
                            ),
                    ),
                )
                .then(
                    Command::literal("del").then(
                        Command::argument("name", ArgType::Word)
                            .suggests(|p, _, req| suggest_portals(p, req))
                            .executes(|plugin, _ctx, inv| cmd_portal_del(plugin, inv)),
                    ),
                )
                .then(
                    Command::literal("delete").then(
                        Command::argument("name", ArgType::Word)
                            .suggests(|p, _, req| suggest_portals(p, req))
                            .executes(|plugin, _ctx, inv| cmd_portal_del(plugin, inv)),
                    ),
                )
                .then(
                    Command::literal("remove").then(
                        Command::argument("name", ArgType::Word)
                            .suggests(|p, _, req| suggest_portals(p, req))
                            .executes(|plugin, _ctx, inv| cmd_portal_del(plugin, inv)),
                    ),
                )
                .then(
                    Command::literal("link").then(
                        Command::argument("kind", ArgType::Word)
                            .suggests(|_, _, req| suggest_static(req, &["nether", "end"]))
                            .then(
                                Command::argument("target", ArgType::Word)
                                    .suggests(|p, _, req| suggest_targets(p, req))
                                    .executes(|plugin, _ctx, inv| cmd_portal_link(plugin, inv, None))
                                    .then(
                                        Command::argument("world", ArgType::Word)
                                            .suggests(|p, _, req| suggest_worlds(p, req))
                                            .executes(|plugin, _ctx, inv| {
                                                let w = inv.string("world").map(str::to_owned);
                                                cmd_portal_link(plugin, inv, w)
                                            }),
                                    ),
                            ),
                    ),
                ),
        )
        // /mw gui
        .then(Command::literal("gui").executes(|plugin, ctx, inv| {
            if !check_perm(plugin, inv, PERM_CMD_GUI) {
                return Ok(0);
            }
            let Sender::Player(uuid) = inv.sender() else {
                let msg = plugin.state.messages.read().prefixed("general.player-only", &[]);
                let _ = inv.reply(&msg);
                return Ok(0);
            };
            open_view(&plugin.state, ctx, uuid, GuiView::WorldList { page: 0 })?;
            Ok(1)
        }))
        // /mw reload
        .then(Command::literal("reload").executes(|plugin, _ctx, inv| cmd_reload(plugin, inv)))
}

fn check_perm(plugin: &WorldMgr, inv: &Invocation<'_>, node: &str) -> bool {
    if sender_has_permission(inv.sender(), node) {
        return true;
    }
    let msg = plugin
        .state
        .messages
        .read()
        .prefixed("general.no-permission", &[]);
    let _ = inv.reply(&msg);
    false
}

fn resolve_target_world_name(plugin: &WorldMgr, inv: &Invocation<'_>, explicit: Option<String>) -> Option<String> {
    if let Some(name) = explicit {
        return Some(name);
    }
    if let Some(wh) = inv.world()
        && let Some(wname) = plugin.state.world_name_for_handle(wh)
    {
        return Some(wname);
    }
    if let Sender::Player(uuid) = inv.sender()
        && let Ok(info) = Player::new(uuid).info()
        && let Some(wname) = plugin.state.world_name_for_handle(info.world)
    {
        return Some(wname);
    }
    Some(plugin.state.main_world_name())
}

fn cmd_list(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_LIST) {
        return Ok(0);
    }
    plugin.state.sync_loaded_worlds();
    let names = plugin.state.all_world_names();
    let counts = plugin.state.online_counts_by_world();
    let msgs = plugin.state.messages.read().clone();

    let count_str = names.len().to_string();
    let _ = inv.reply(&msgs.prefixed("world.list-header", &[("count", &count_str)]));
    for wname in &names {
        let cfg = plugin
            .state
            .get_world_config(wname)
            .map(|(_, c)| c)
            .unwrap_or_default();
        let loaded = plugin.state.is_world_loaded(wname);
        let status = if loaded {
            msgs.raw("general.status-loaded")
        } else {
            msgs.raw("general.status-unloaded")
        };
        let players = counts
            .get(&wname.to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
            .to_string();
        let line = msgs.text(
            "world.list-entry",
            &[
                ("world", wname),
                ("status", status),
                ("environment", cfg.environment.as_str()),
                ("difficulty", cfg.difficulty.as_str()),
                ("players", &players),
            ],
        );
        let _ = inv.reply(&line);
    }
    Ok(1)
}

fn cmd_info(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_INFO) {
        return Ok(0);
    }
    plugin.state.sync_loaded_worlds();
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some((canonical, cfg)) = plugin.state.get_world_config(&wname) else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-found", &[("world", &wname)]));
        return Ok(0);
    };

    let loaded = plugin.state.is_world_loaded(&canonical);
    let players = plugin.state.online_count_in_world(&canonical);
    let on = msgs.raw("general.on");
    let off = msgs.raw("general.off");
    let b = |v: bool| if v { on } else { off };
    let limit = if cfg.player_limit < 0 {
        msgs.raw("general.unlimited").to_owned()
    } else {
        cfg.player_limit.to_string()
    };

    let _ = inv.reply(&msgs.prefixed("world.info-header", &[("world", &canonical)]));
    let rows: Vec<(&str, String)> = vec![
        (
            "Status",
            if loaded {
                msgs.raw("general.status-loaded").to_owned()
            } else {
                msgs.raw("general.status-unloaded").to_owned()
            },
        ),
        ("Environment", cfg.environment.as_str().to_owned()),
        ("Difficulty", cfg.difficulty.as_str().to_owned()),
        ("Gamemode", cfg.gamemode.as_str().to_owned()),
        ("PvP", b(cfg.pvp).to_owned()),
        ("Hunger", b(cfg.hunger).to_owned()),
        ("Health Regen", b(cfg.health_regen).to_owned()),
        ("Keep Inventory", cfg.keep_inventory.map_or("DEFAULT", b).to_owned()),
        ("Keep Spawn Loaded", b(cfg.keep_spawn_loaded).to_owned()),
        ("Remember Last Pos", b(cfg.remember_last_player_pos).to_owned()),
        (
            "Bed Respawn",
            match cfg.bed_respawn_mode {
                BedRespawnMode::Enabled => "ENABLED",
                BedRespawnMode::Disabled => "DISABLED",
                BedRespawnMode::Ignored => "IGNORED",
            }
            .to_owned(),
        ),
        (
            "Respawn World",
            cfg.respawn_world.clone().unwrap_or_else(|| "Default".to_owned()),
        ),
        (
            "Nether Portal",
            cfg.default_nether_portal.clone().unwrap_or_else(|| "Default".to_owned()),
        ),
        (
            "End Portal",
            cfg.default_end_portal.clone().unwrap_or_else(|| "Default".to_owned()),
        ),
        (
            "Advancements",
            if !cfg.advancements_enabled {
                "DISABLED"
            } else if cfg.advancements_silent {
                "SILENT"
            } else {
                "ENABLED"
            }
            .to_owned(),
        ),
        ("Form Ice / Snow", format!("{} / {}", b(cfg.form_ice), b(cfg.form_snow))),
        ("Players", format!("{players} / {limit}")),
        (
            "Time Lock",
            cfg.time_lock
                .map_or_else(|| "None".to_owned(), |t| t.to_string()),
        ),
        (
            "Weather",
            cfg.weather
                .map_or_else(|| "Natural".to_owned(), |w| w.as_str().to_owned()),
        ),
        (
            "Denied Creatures",
            if cfg.denied_creatures.is_empty() {
                "None".to_owned()
            } else {
                cfg.denied_creatures.join(", ")
            },
        ),
    ];
    for (k, v) in rows {
        let _ = inv.reply(&msgs.text("world.info-line", &[("key", k), ("value", &v)]));
    }
    Ok(1)
}

fn cmd_tp(plugin: &WorldMgr, inv: &Invocation<'_>, has_player_arg: bool) -> Result<i32> {
    let required_perm = if has_player_arg {
        PERM_CMD_TP_OTHERS
    } else {
        PERM_CMD_TP
    };
    if !check_perm(plugin, inv, required_perm) {
        return Ok(0);
    }
    let Some(target) = inv.string("target") else {
        return Ok(0);
    };
    let (target_uuid, other_name) = if has_player_arg {
        let Some(pname) = inv.string("player") else {
            return Ok(0);
        };
        let Ok(p) = Player::find(pname) else {
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("general.player-not-found", &[("player", pname)]);
            let _ = inv.reply(&msg);
            return Ok(0);
        };
        (p.uuid(), Some(pname.to_owned()))
    } else {
        let Sender::Player(uuid) = inv.sender() else {
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("general.player-only", &[]);
            let _ = inv.reply(&msg);
            return Ok(0);
        };
        (uuid, None)
    };

    let notify_sender = match inv.sender() {
        Sender::Player(u) if u.to_u128() != target_uuid.to_u128() => Some(u),
        _ => None,
    };
    let ok = teleport_player_to_target(&plugin.state, target_uuid, target, notify_sender);
    if ok
        && let Some(ref pname) = other_name
        && matches!(inv.sender(), Sender::Console)
    {
        let msg = plugin
            .state
            .messages
            .read()
            .prefixed("teleport.success-other", &[("player", pname), ("target", target)]);
        let _ = inv.reply(&msg);
    }
    Ok(i32::from(ok))
}

/// Teleports `target_player` to a named portal or world (honoring cooldown, enter permission,
/// `playerLimit`, and `rememberLastPlayerPos`).
pub fn teleport_player_to_target(
    state: &Arc<WorldState>,
    target_player: Uuid,
    target_name: &str,
    notify_initiator: Option<Uuid>,
) -> bool {
    state.sync_loaded_worlds();
    let msgs = state.messages.read().clone();
    let p = Player::new(target_player);
    let is_admin = player_has_permission(target_player, PERM_ADMIN);

    if notify_initiator.is_none()
        && !is_admin
        && let Err(secs) = state.check_and_touch_teleport_cooldown(target_player)
    {
        let sec_str = format!("{secs:.1}");
        let _ = p.send(msgs.prefixed("teleport.cooldown", &[("seconds", &sec_str)]));
        return false;
    }

    let Some(mut dest) = state.resolve_destination(target_name) else {
        let msg = msgs.prefixed("general.world-not-found", &[("world", target_name)]);
        let _ = p.send(msg);
        return false;
    };

    let Some(handle) = state.find_loaded_handle(&dest.world) else {
        let msg = msgs.prefixed("general.world-not-loaded", &[("world", &dest.world)]);
        let _ = p.send(msg);
        return false;
    };

    let cfg = state.config.read().clone();
    if cfg.use_world_enter_permissions
        && !is_admin
        && !player_has_permission(target_player, &world_perm("enter", &dest.world))
    {
        let _ = p.send(msgs.prefixed("teleport.enter-denied", &[("world", &dest.world)]));
        return false;
    }

    if let Some((_, wcfg)) = state.get_world_config(&dest.world) {
        if !is_admin && wcfg.player_limit >= 0 {
            let count = state.online_count_in_world(&dest.world);
            if count >= wcfg.player_limit as usize {
                let lim = wcfg.player_limit.to_string();
                let _ = p.send(
                    msgs.prefixed("teleport.world-full", &[("world", &dest.world), ("limit", &lim)]),
                );
                return false;
            }
        }
        // Restore last position when teleporting directly to a world with `rememberLastPlayerPos`.
        let is_direct_world = state.portals.read().get(target_name).is_none();
        let can_keep_last = !cfg.keep_last_position_permission_enabled
            || player_has_permission(target_player, PERM_KEEP_LAST_POS);
        if is_direct_world
            && wcfg.remember_last_player_pos
            && can_keep_last
            && let Some(saved) = state.get_last_position(target_player, &dest.world)
        {
            dest.x = saved.x;
            dest.y = saved.y;
            dest.z = saved.z;
            dest.yaw = saved.yaw;
            dest.pitch = saved.pitch;
        }
    }

    let loc = dest.to_location(handle);
    if p.move_to(&loc).is_err() {
        let _ = p.send(msgs.prefixed("general.world-not-loaded", &[("world", &dest.world)]));
        return false;
    }

    let _ = p.send(msgs.prefixed("teleport.success", &[("target", &dest.label)]));
    if let Some(init) = notify_initiator {
        let pname = p.name().unwrap_or_else(|_| "player".to_owned());
        let _ = Player::new(init).send(msgs.prefixed(
            "teleport.success-other",
            &[("player", &pname), ("target", &dest.label)],
        ));
    }
    true
}

fn cmd_spawn(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_SPAWN) {
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let msg = plugin.state.messages.read().prefixed("general.player-only", &[]);
        let _ = inv.reply(&msg);
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let Some(handle) = plugin.state.find_loaded_handle(&wname) else {
        let msg = plugin
            .state
            .messages
            .read()
            .prefixed("general.world-not-loaded", &[("world", &wname)]);
        let _ = inv.reply(&msg);
        return Ok(0);
    };

    if let Some(saved) = plugin.state.configured_world_spawn(&wname) {
        let loc = Location {
            world: handle,
            pos: Vec3 {
                x: saved.x,
                y: saved.y,
                z: saved.z,
            },
            yaw: saved.yaw,
            pitch: saved.pitch,
        };
        let _ = Player::new(uuid).move_to(&loc);
        let msg = plugin
            .state
            .messages
            .read()
            .prefixed("teleport.success", &[("target", &wname)]);
        let _ = inv.reply(&msg);
        return Ok(1);
    }

    // Query live world spawn on the world's owner, then move the player there.
    let st = Arc::clone(&plugin.state);
    let wn = wname.clone();
    let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
        let spawn = wctx.world(handle).spawn_point().unwrap_or(Location {
            world: handle,
            pos: Vec3 {
                x: 0.5,
                y: 64.0,
                z: 0.5,
            },
            yaw: 0.0,
            pitch: 0.0,
        });
        let _ = Player::new(uuid).move_to(&spawn);
        let msg = st
            .messages
            .read()
            .prefixed("teleport.success", &[("target", &wn)]);
        let _ = Player::new(uuid).send(msg);
        Ok(())
    });
    Ok(1)
}

fn cmd_setspawn(plugin: &WorldMgr, ctx: &Ctx<'_>, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_SETSPAWN) {
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let msg = plugin.state.messages.read().prefixed("general.player-only", &[]);
        let _ = inv.reply(&msg);
        return Ok(0);
    };
    let loc = ctx.player(uuid).location()?;
    let wname = plugin
        .state
        .world_name_for_handle(loc.world)
        .unwrap_or_else(|| plugin.state.main_world_name());

    let saved = SavedLocation::new(
        Some(wname.clone()),
        loc.pos.x,
        loc.pos.y,
        loc.pos.z,
        loc.yaw,
        loc.pitch,
    );
    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(wname.clone())
            .or_default();
        entry.spawn = Some(saved);
    }
    let _ = plugin.state.save_worlds();
    let target_handle = loc.world;
    let _ = scheduler::run_on(Owner::World(target_handle), 0, move |wctx| {
        wctx.world(target_handle).set_spawn_point(&loc)
    });

    let msg = plugin
        .state
        .messages
        .read()
        .prefixed("world.spawn-set", &[("world", &wname)]);
    let _ = inv.reply(&msg);
    Ok(1)
}

fn cmd_create(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_CREATE) {
        return Ok(0);
    }
    let Some(name) = inv.string("name") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    if plugin.state.is_world_loaded(name) {
        let _ = inv.reply(&msgs.prefixed("general.world-already-exists", &[("world", name)]));
        return Ok(0);
    }
    let env_raw = inv.string("env").unwrap_or("NORMAL");
    let Some(env) = WorldEnvironment::parse(env_raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[("value", env_raw), ("valid", "NORMAL, NETHER, THE_END")],
        ));
        return Ok(0);
    };
    let generator = inv.string("generator").unwrap_or("");
    let seed = inv.int("seed");

    match World::create(name, env.to_abi(), generator, seed) {
        Ok(world) => {
            let mut cfg = WorldConfig {
                loaded: true,
                environment: env,
                generator: (!generator.is_empty()).then(|| generator.to_owned()),
                seed,
                ..WorldConfig::default()
            };
            if let Some((_, existing)) = plugin.state.get_world_config(name) {
                cfg = existing;
                cfg.loaded = true;
                cfg.environment = env;
            }
            plugin
                .state
                .worlds
                .write()
                .worlds
                .insert(name.to_owned(), cfg);
            let _ = plugin.state.save_worlds();
            plugin.state.register_loaded_world(world.0, name, "");

            let _ = inv.reply(&msgs.prefixed(
                "world.created",
                &[("world", name), ("environment", env.as_str())],
            ));
            Ok(1)
        }
        Err(_) => {
            let _ = inv.reply(&msgs.prefixed("world.create-failed", &[("world", name)]));
            Ok(0)
        }
    }
}

fn cmd_load(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_LOAD) {
        return Ok(0);
    }
    let Some(name) = inv.string("world") else {
        return Ok(0);
    };
    let notify = match inv.sender() {
        Sender::Player(u) => Some(u),
        _ => None,
    };
    let ok = load_world_by_name(&plugin.state, name, notify);
    if notify.is_none() {
        let msgs = plugin.state.messages.read().clone();
        let key = if ok { "world.loaded" } else { "world.load-failed" };
        let _ = inv.reply(&msgs.prefixed(key, &[("world", name)]));
    }
    Ok(i32::from(ok))
}

/// Loads a configured or existing extra world by name.
pub fn load_world_by_name(state: &Arc<WorldState>, name: &str, notify_player: Option<Uuid>) -> bool {
    let msgs = state.messages.read().clone();
    if state.is_world_loaded(name) {
        if let Some(p) = notify_player {
            let _ = Player::new(p).send(msgs.prefixed("general.world-already-loaded", &[("world", name)]));
        }
        return true;
    }
    let (canonical, cfg) = state
        .get_world_config(name)
        .unwrap_or_else(|| (name.to_owned(), WorldConfig::default()));
    let generator = cfg.generator.as_deref().unwrap_or("");
    match World::create(&canonical, cfg.environment.to_abi(), generator, cfg.seed) {
        Ok(world) => {
            state.register_loaded_world(world.0, &canonical, "");
            if let Some(entry) = state.worlds.write().worlds.get_mut(&canonical) {
                entry.loaded = true;
            }
            let _ = state.save_worlds();
            if let Some(p) = notify_player {
                let _ = Player::new(p).send(msgs.prefixed("world.loaded", &[("world", &canonical)]));
            }
            true
        }
        Err(_) => {
            if let Some(p) = notify_player {
                let _ = Player::new(p).send(msgs.prefixed("world.load-failed", &[("world", &canonical)]));
            }
            false
        }
    }
}

fn cmd_unload(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_UNLOAD) {
        return Ok(0);
    }
    let Some(name) = inv.string("world") else {
        return Ok(0);
    };
    let notify = match inv.sender() {
        Sender::Player(u) => Some(u),
        _ => None,
    };
    let ok = unload_world_by_name(&plugin.state, name, notify);
    if notify.is_none() {
        let msgs = plugin.state.messages.read().clone();
        let key = if ok { "world.unloaded" } else { "world.unload-failed" };
        let _ = inv.reply(&msgs.prefixed(key, &[("world", name)]));
    }
    Ok(i32::from(ok))
}

/// Safely evacuates players and unloads an extra world.
pub fn unload_world_by_name(state: &Arc<WorldState>, name: &str, notify_player: Option<Uuid>) -> bool {
    state.sync_loaded_worlds();
    let msgs = state.messages.read().clone();
    let main_world = state.main_world_name();
    if name.eq_ignore_ascii_case(&main_world) {
        if let Some(p) = notify_player {
            let _ = Player::new(p).send(msgs.prefixed("world.unload-main-denied", &[("world", name)]));
        }
        return false;
    }
    let Some(handle) = state.find_loaded_handle(name) else {
        if let Some(p) = notify_player {
            let _ = Player::new(p).send(msgs.prefixed("general.world-not-loaded", &[("world", name)]));
        }
        return false;
    };

    // Evacuate any players currently in the target world to main world spawn.
    if let Some(main_handle) = state.find_loaded_handle(&main_world)
        && let Ok(positions) = Player::positions()
    {
        let fallback_dest = state
            .resolve_world_destination(&main_world)
            .map(|d| d.to_location(main_handle))
            .unwrap_or(Location {
                world: main_handle,
                pos: Vec3 {
                    x: 0.5,
                    y: 64.0,
                    z: 0.5,
                },
                yaw: 0.0,
                pitch: 0.0,
            });
        for pos in positions {
            if pos.world.index == handle.index && pos.world.generation == handle.generation {
                let _ = Player::new(pos.player).move_to(&fallback_dest);
            }
        }
    }

    match World(handle).unload(true) {
        Ok(()) => {
            state.unregister_loaded_world(handle);
            if let Some((canonical, _)) = state.get_world_config(name)
                && let Some(entry) = state.worlds.write().worlds.get_mut(&canonical)
            {
                entry.loaded = false;
            }
            let _ = state.save_worlds();
            if let Some(p) = notify_player {
                let _ = Player::new(p).send(msgs.prefixed("world.unloaded", &[("world", name)]));
            }
            true
        }
        Err(_) => {
            if let Some(p) = notify_player {
                let _ = Player::new(p).send(msgs.prefixed("world.unload-failed", &[("world", name)]));
            }
            false
        }
    }
}

fn cmd_delete(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_DELETE) {
        return Ok(0);
    }
    let Some(name) = inv.string("world") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let main_world = plugin.state.main_world_name();
    if name.eq_ignore_ascii_case(&main_world) {
        let _ = inv.reply(&msgs.prefixed("world.delete-main-denied", &[("world", name)]));
        return Ok(0);
    }
    if plugin.state.is_world_loaded(name) && !unload_world_by_name(&plugin.state, name, None) {
        let _ = inv.reply(&msgs.prefixed("world.delete-failed", &[("world", name)]));
        return Ok(0);
    }

    let removed_key = plugin
        .state
        .get_world_config(name)
        .map(|(k, _)| k);
    if let Some(ref k) = removed_key {
        plugin.state.worlds.write().worlds.remove(k);
        let _ = plugin.state.save_worlds();
    }

    // Attempt to remove extra world folder in server working directory if safe single path segment.
    let safe_segment = !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..");
    if safe_segment {
        let folder = std::path::Path::new(name);
        if folder.is_dir() && folder.join("level.dat").is_file() {
            let _ = fs::remove_dir_all(folder);
        }
    }

    if removed_key.is_some() {
        let _ = inv.reply(&msgs.prefixed("world.deleted", &[("world", name)]));
        Ok(1)
    } else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-found", &[("world", name)]));
        Ok(0)
    }
}

fn cmd_save(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_SAVE) {
        return Ok(0);
    }
    plugin.state.sync_loaded_worlds();
    let msgs = plugin.state.messages.read().clone();
    let sender = inv.sender();

    if world_arg
        .as_deref()
        .is_some_and(|w| w.eq_ignore_ascii_case("all"))
    {
        let handles: Vec<soulshale_plugin::abi::WorldHandle> = plugin
            .state
            .loaded_by_name
            .read()
            .values()
            .map(|w| w.handle)
            .collect();
        let count = handles.len();
        let st = Arc::clone(&plugin.state);
        let _ = scheduler::run_on(Owner::Exclusive, 0, move |ectx| {
            for h in handles {
                let _ = soulshale_plugin::raw::worlds::save_now(ectx, h, true);
            }
            let cstr = count.to_string();
            let msg = st.messages.read().prefixed("world.saved-all", &[("count", &cstr)]);
            if let Sender::Player(u) = sender {
                let _ = Player::new(u).send(msg);
            }
            Ok(())
        });
        if !matches!(sender, Sender::Player(_)) {
            let cstr = count.to_string();
            let _ = inv.reply(&msgs.prefixed("world.saved-all", &[("count", &cstr)]));
        }
        return Ok(1);
    }

    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let Some(handle) = plugin.state.find_loaded_handle(&wname) else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-loaded", &[("world", &wname)]));
        return Ok(0);
    };
    let st = Arc::clone(&plugin.state);
    let wn = wname.clone();
    let _ = scheduler::run_on(Owner::Exclusive, 0, move |ectx| {
        let _ = soulshale_plugin::raw::worlds::save_now(ectx, handle, true);
        if let Sender::Player(u) = sender {
            let msg = st.messages.read().prefixed("world.saved", &[("world", &wn)]);
            let _ = Player::new(u).send(msg);
        }
        Ok(())
    });
    if !matches!(sender, Sender::Player(_)) {
        let _ = inv.reply(&msgs.prefixed("world.saved", &[("world", &wname)]));
    }
    Ok(1)
}

fn cmd_gamemode(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_GAMEMODE) {
        return Ok(0);
    }
    let Some(mode_raw) = inv.string("mode") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(mode) = WorldGameMode::parse(mode_raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[
                ("value", mode_raw),
                ("valid", "NONE, SURVIVAL, CREATIVE, ADVENTURE, SPECTATOR"),
            ],
        ));
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        entry.gamemode = mode;
    }
    let _ = plugin.state.save_worlds();

    // Apply immediately to players currently in that world if mode != NONE.
    if let Some(gm_abi) = mode.to_abi()
        && let Some(handle) = plugin.state.find_loaded_handle(&canonical)
        && let Ok(positions) = Player::positions()
    {
        for pos in positions {
            if pos.world.index == handle.index && pos.world.generation == handle.generation {
                let p_uuid = pos.player;
                let _ = scheduler::run_on(Owner::of_entity(p_uuid), 0, move |pctx| {
                    pctx.player(p_uuid).set_game_mode(i64::from(gm_abi))
                });
            }
        }
    }

    let _ = inv.reply(&msgs.prefixed(
        "world.property-updated",
        &[
            ("property", "gamemode"),
            ("world", &canonical),
            ("value", mode.as_str()),
        ],
    ));
    Ok(1)
}

fn cmd_difficulty(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_DIFFICULTY) {
        return Ok(0);
    }
    let Some(diff_raw) = inv.string("diff") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(diff) = WorldDifficulty::parse(diff_raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[("value", diff_raw), ("valid", "PEACEFUL, EASY, NORMAL, HARD")],
        ));
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        entry.difficulty = diff;
    }
    let _ = plugin.state.save_worlds();

    if let Some(handle) = plugin.state.find_loaded_handle(&canonical) {
        let abi_val = diff.to_abi();
        let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
            wctx.world(handle).set_difficulty(abi_val)
        });
    }

    let _ = inv.reply(&msgs.prefixed(
        "world.property-updated",
        &[
            ("property", "difficulty"),
            ("world", &canonical),
            ("value", diff.as_str()),
        ],
    ));
    Ok(1)
}

fn cmd_pvp(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_PVP) {
        return Ok(0);
    }
    let Some(raw) = inv.string("state") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let enabled = match raw.to_ascii_lowercase().as_str() {
        "on" | "true" | "enable" | "enabled" | "1" => true,
        "off" | "false" | "disable" | "disabled" | "0" => false,
        _ => {
            let _ = inv.reply(&msgs.prefixed(
                "general.invalid-value",
                &[("value", raw), ("valid", "on, off")],
            ));
            return Ok(0);
        }
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        entry.pvp = enabled;
    }
    let _ = plugin.state.save_worlds();

    let val_str = if enabled {
        msgs.raw("general.on")
    } else {
        msgs.raw("general.off")
    };
    let _ = inv.reply(&msgs.prefixed(
        "world.property-updated",
        &[("property", "pvp"), ("world", &canonical), ("value", val_str)],
    ));
    Ok(1)
}

fn cmd_weather(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
    hold: bool,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_WEATHER) {
        return Ok(0);
    }
    let Some(raw) = inv.string("weather") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(weather) = WeatherSetting::parse(raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[("value", raw), ("valid", "clear, rain, thunder")],
        ));
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        entry.weather = Some(weather);
        entry.weather_hold = hold;
    }
    let _ = plugin.state.save_worlds();

    if let Some(handle) = plugin.state.find_loaded_handle(&canonical) {
        let _ = World(handle).set_weather(weather.to_abi(), 6000);
    }

    let _ = inv.reply(&msgs.prefixed(
        "world.weather-set",
        &[("world", &canonical), ("value", weather.as_str())],
    ));
    Ok(1)
}

fn cmd_time(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
    lock: bool,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_TIME) {
        return Ok(0);
    }
    let Some(raw) = inv.string("value") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(ticks) = parse_time_value(raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[
                ("value", raw),
                ("valid", "day, noon, sunset, night, midnight, sunrise, or ticks"),
            ],
        ));
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    if let Some(handle) = plugin.state.find_loaded_handle(&canonical) {
        let _ = World(handle).set_time(ticks);
    }
    if lock {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        entry.time_lock = Some(ticks);
        drop(worlds);
        let _ = plugin.state.save_worlds();
    }

    let tick_str = ticks.to_string();
    let key = if lock { "world.time-locked" } else { "world.time-set" };
    let _ = inv.reply(&msgs.prefixed(key, &[("world", &canonical), ("value", &tick_str)]));
    Ok(1)
}

fn cmd_time_unlock(plugin: &WorldMgr, inv: &Invocation<'_>, world_arg: Option<String>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_TIME) {
        return Ok(0);
    }
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);
    if let Some(entry) = plugin.state.worlds.write().worlds.get_mut(&canonical) {
        entry.time_lock = None;
    }
    let _ = plugin.state.save_worlds();
    let msg = plugin
        .state
        .messages
        .read()
        .prefixed("world.time-unlocked", &[("world", &canonical)]);
    let _ = inv.reply(&msg);
    Ok(1)
}

fn cmd_portal_list(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_PORTAL) {
        return Ok(0);
    }
    let portals = plugin.state.portals_snapshot();
    let msgs = plugin.state.messages.read().clone();
    let count = portals.len().to_string();
    let _ = inv.reply(&msgs.prefixed("portal.list-header", &[("count", &count)]));
    for p in portals {
        let x = format!("{:.1}", p.x);
        let y = format!("{:.1}", p.y);
        let z = format!("{:.1}", p.z);
        let _ = inv.reply(&msgs.text(
            "portal.list-entry",
            &[
                ("portal", &p.name),
                ("world", &p.world),
                ("x", &x),
                ("y", &y),
                ("z", &z),
            ],
        ));
    }
    Ok(1)
}

fn cmd_portal_set(
    plugin: &WorldMgr,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    target: Option<String>,
) -> Result<i32> {
    if !sender_has_permission(inv.sender(), PERM_CMD_PORTAL)
        && !sender_has_permission(inv.sender(), PERM_PORTAL_CREATE)
    {
        let msg = plugin
            .state
            .messages
            .read()
            .prefixed("general.no-permission", &[]);
        let _ = inv.reply(&msg);
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let msg = plugin.state.messages.read().prefixed("general.player-only", &[]);
        let _ = inv.reply(&msg);
        return Ok(0);
    };
    let Some(name) = inv.string("name") else {
        return Ok(0);
    };
    let loc = ctx.player(uuid).location()?;
    let wname = plugin
        .state
        .world_name_for_handle(loc.world)
        .unwrap_or_else(|| plugin.state.main_world_name());

    let entry = PortalEntry::new(
        name,
        wname,
        loc.pos.x,
        loc.pos.y,
        loc.pos.z,
        loc.yaw,
        loc.pitch,
        target,
    );
    plugin.state.portals.write().insert(entry);
    let _ = plugin.state.save_portals();

    let msg = plugin
        .state
        .messages
        .read()
        .prefixed("portal.created", &[("portal", name)]);
    let _ = inv.reply(&msg);
    Ok(1)
}

fn cmd_portal_del(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_PORTAL) {
        return Ok(0);
    }
    let Some(name) = inv.string("name") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    if plugin.state.portals.write().remove(name).is_some() {
        let _ = plugin.state.save_portals();
        let _ = inv.reply(&msgs.prefixed("portal.deleted", &[("portal", name)]));
        Ok(1)
    } else {
        let _ = inv.reply(&msgs.prefixed("portal.not-found", &[("portal", name)]));
        Ok(0)
    }
}

fn cmd_portal_link(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_PORTAL) {
        return Ok(0);
    }
    let (Some(kind), Some(target)) = (inv.string("kind"), inv.string("target")) else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds
            .worlds
            .entry(canonical.clone())
            .or_default();
        match kind.to_ascii_lowercase().as_str() {
            "nether" => entry.default_nether_portal = Some(target.to_owned()),
            "end" => entry.default_end_portal = Some(target.to_owned()),
            _ => {
                let _ = inv.reply(&msgs.prefixed(
                    "general.invalid-value",
                    &[("value", kind), ("valid", "nether, end")],
                ));
                return Ok(0);
            }
        }
    }
    let _ = plugin.state.save_worlds();
    let _ = inv.reply(&msgs.prefixed(
        "portal.linked",
        &[("type", kind), ("world", &canonical), ("target", target)],
    ));
    Ok(1)
}

fn cmd_reload(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_RELOAD) {
        return Ok(0);
    }
    match plugin.state.reload() {
        Ok(()) => {
            plugin.state.sync_loaded_worlds();
            let worlds = plugin.state.worlds_snapshot();
            for (wname, wcfg) in &worlds {
                if let Some(handle) = plugin.state.find_loaded_handle(wname) {
                    apply_world_config_live(None, handle, wcfg);
                }
            }
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("general.reloaded", &[]);
            let _ = inv.reply(&msg);
            Ok(1)
        }
        Err(err) => {
            let _ = inv.reply(&parse_formatted_text(&format!("&cReload failed: {err}")));
            Ok(0)
        }
    }
}

#[derive(Clone, Copy)]
enum WorldBoolProp {
    Hunger,
    RememberLastPos,
    KeepSpawnLoaded,
    AutoLoad,
}

fn build_info_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name)
        .executes(|plugin, _ctx, inv| cmd_info(plugin, inv, None))
        .then(
            Command::argument("world", ArgType::Word)
                .suggests(|p, _, req| suggest_worlds(p, req))
                .executes(|plugin, _ctx, inv| {
                    let w = inv.string("world").map(str::to_owned);
                    cmd_info(plugin, inv, w)
                }),
        )
}

fn build_gamemode_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("mode", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["NONE", "SURVIVAL", "CREATIVE", "ADVENTURE", "SPECTATOR"]))
            .executes(|plugin, _ctx, inv| cmd_gamemode(plugin, inv, None))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_gamemode(plugin, inv, w)
                    }),
            ),
    )
}

fn build_difficulty_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("diff", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["PEACEFUL", "EASY", "NORMAL", "HARD"]))
            .executes(|plugin, _ctx, inv| cmd_difficulty(plugin, inv, None))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_difficulty(plugin, inv, w)
                    }),
            ),
    )
}

fn build_pvp_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("state", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["on", "off"]))
            .executes(|plugin, _ctx, inv| cmd_pvp(plugin, inv, None))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_pvp(plugin, inv, w)
                    }),
            ),
    )
}

fn build_time_lock_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("value", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["day", "noon", "sunset", "night", "midnight", "sunrise"]))
            .executes(|plugin, _ctx, inv| cmd_time(plugin, inv, None, true))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_time(plugin, inv, w, true)
                    }),
            ),
    )
}

fn build_bool_toggle_branch(
    name: &str,
    perm: &'static str,
    prop: WorldBoolProp,
) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("state", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["on", "off", "enable", "disable", "yes", "no"]))
            .executes(move |plugin, _ctx, inv| cmd_world_bool(plugin, inv, None, perm, prop))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(move |plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_world_bool(plugin, inv, w, perm, prop)
                    }),
            ),
    )
}

fn build_bedrespawn_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("state", ArgType::Word)
            .suggests(|_, _, req| suggest_static(req, &["on", "off", "enabled", "disabled", "ignored"]))
            .executes(|plugin, _ctx, inv| cmd_bedrespawn(plugin, inv, None))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(|plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_bedrespawn(plugin, inv, w)
                    }),
            ),
    )
}

fn build_spawn_rule_branch(name: &str, allow: bool) -> Command<WorldMgr, Concurrent> {
    Command::literal(name).then(
        Command::argument("mob", ArgType::Word)
            .executes(move |plugin, _ctx, inv| cmd_spawn_rule(plugin, inv, None, allow))
            .then(
                Command::argument("world", ArgType::Word)
                    .suggests(|p, _, req| suggest_worlds(p, req))
                    .executes(move |plugin, _ctx, inv| {
                        let w = inv.string("world").map(str::to_owned);
                        cmd_spawn_rule(plugin, inv, w, allow)
                    }),
            ),
    )
}

fn build_set_portal_shortcut(name: &str, kind: &'static str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name)
        .executes(move |plugin, _ctx, inv| cmd_set_portal_shortcut(plugin, inv, kind, None, None))
        .then(
            Command::argument("target", ArgType::Word)
                .suggests(|p, _, req| suggest_targets(p, req))
                .executes(move |plugin, _ctx, inv| {
                    let t = inv.string("target").map(str::to_owned);
                    cmd_set_portal_shortcut(plugin, inv, kind, t, None)
                })
                .then(
                    Command::argument("world", ArgType::Word)
                        .suggests(|p, _, req| suggest_worlds(p, req))
                        .executes(move |plugin, _ctx, inv| {
                            let t = inv.string("target").map(str::to_owned);
                            let w = inv.string("world").map(str::to_owned);
                            cmd_set_portal_shortcut(plugin, inv, kind, t, w)
                        }),
                ),
        )
}

fn build_evacuate_branch(name: &str) -> Command<WorldMgr, Concurrent> {
    Command::literal(name)
        .executes(|plugin, _ctx, inv| cmd_evacuate(plugin, inv, None))
        .then(
            Command::argument("world", ArgType::Word)
                .suggests(|p, _, req| suggest_worlds(p, req))
                .executes(|plugin, _ctx, inv| {
                    let w = inv.string("world").map(str::to_owned);
                    cmd_evacuate(plugin, inv, w)
                }),
        )
}

fn parse_bool_flag(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "on" | "true" | "enable" | "enabled" | "yes" | "1" => Some(true),
        "off" | "false" | "disable" | "disabled" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn cmd_world_bool(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
    perm: &str,
    prop: WorldBoolProp,
) -> Result<i32> {
    if !check_perm(plugin, inv, perm) {
        return Ok(0);
    }
    let Some(raw) = inv.string("state") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(enabled) = parse_bool_flag(raw) else {
        let _ = inv.reply(&msgs.prefixed(
            "general.invalid-value",
            &[("value", raw), ("valid", "on, off")],
        ));
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);

    let prop_name = {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds.worlds.entry(canonical.clone()).or_default();
        match prop {
            WorldBoolProp::Hunger => {
                entry.hunger = enabled;
                "hunger"
            }
            WorldBoolProp::RememberLastPos => {
                entry.remember_last_player_pos = enabled;
                "rememberLastPlayerPos"
            }
            WorldBoolProp::KeepSpawnLoaded => {
                entry.keep_spawn_loaded = enabled;
                "keepSpawnLoaded"
            }
            WorldBoolProp::AutoLoad => {
                entry.loaded = enabled;
                "autoload"
            }
        }
    };
    let _ = plugin.state.save_worlds();

    let val_str = if enabled {
        msgs.raw("general.on")
    } else {
        msgs.raw("general.off")
    };
    let key = if matches!(prop, WorldBoolProp::AutoLoad) {
        "world.autoload-set"
    } else {
        "world.property-updated"
    };
    let _ = inv.reply(&msgs.prefixed(
        key,
        &[("property", prop_name), ("world", &canonical), ("value", val_str)],
    ));
    Ok(1)
}

fn cmd_bedrespawn(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_BEDRESPAWN) {
        return Ok(0);
    }
    let Some(raw) = inv.string("state") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let (mode, label) = match raw.to_ascii_lowercase().as_str() {
        "on" | "true" | "enable" | "enabled" => (BedRespawnMode::Enabled, "ENABLED"),
        "off" | "false" | "disable" | "disabled" => (BedRespawnMode::Disabled, "DISABLED"),
        "ignore" | "ignored" => (BedRespawnMode::Ignored, "IGNORED"),
        _ => {
            let _ = inv.reply(&msgs.prefixed(
                "general.invalid-value",
                &[("value", raw), ("valid", "enabled, disabled, ignored")],
            ));
            return Ok(0);
        }
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);
    {
        let mut worlds = plugin.state.worlds.write();
        worlds.worlds.entry(canonical.clone()).or_default().bed_respawn_mode = mode;
    }
    let _ = plugin.state.save_worlds();
    let _ = inv.reply(&msgs.prefixed(
        "world.property-updated",
        &[("property", "bedRespawnMode"), ("world", &canonical), ("value", label)],
    ));
    Ok(1)
}

fn cmd_spawn_rule(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
    allow: bool,
) -> Result<i32> {
    let perm = if allow { PERM_CMD_ALLOWSPAWN } else { PERM_CMD_DENYSPAWN };
    if !check_perm(plugin, inv, perm) {
        return Ok(0);
    }
    let Some(mob_raw) = inv.string("mob") else {
        return Ok(0);
    };
    let mob = normalize_entity_name(mob_raw);
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);
    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds.worlds.entry(canonical.clone()).or_default();
        if allow {
            entry.denied_creatures.retain(|e| normalize_entity_name(e) != mob);
        } else if !entry.denied_creatures.iter().any(|e| normalize_entity_name(e) == mob) {
            entry.denied_creatures.push(mob.clone());
        }
    }
    let _ = plugin.state.save_worlds();
    let action = if allow { "allow" } else { "deny" };
    let msg = plugin.state.messages.read().prefixed(
        "world.spawn-rule-added",
        &[("action", action), ("mob", &mob), ("world", &canonical)],
    );
    let _ = inv.reply(&msg);
    Ok(1)
}

fn cmd_set_portal_shortcut(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    kind: &str,
    target: Option<String>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_PORTAL) {
        return Ok(0);
    }
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);
    let clean_target = target.filter(|s| !s.trim().is_empty());
    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds.worlds.entry(canonical.clone()).or_default();
        if kind == "nether" {
            entry.default_nether_portal = clean_target.clone();
        } else {
            entry.default_end_portal = clean_target.clone();
        }
    }
    let _ = plugin.state.save_worlds();
    let label = clean_target.as_deref().unwrap_or("default");
    let msg = plugin.state.messages.read().prefixed(
        "portal.linked",
        &[("type", kind), ("world", &canonical), ("target", label)],
    );
    let _ = inv.reply(&msg);
    Ok(1)
}

fn cmd_evacuate(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_EVACUATE) {
        return Ok(0);
    }
    plugin.state.sync_loaded_worlds();
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(handle) = plugin.state.find_loaded_handle(&wname) else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-loaded", &[("world", &wname)]));
        return Ok(0);
    };
    let main_world = plugin.state.main_world_name();
    let Some(main_handle) = plugin.state.find_loaded_handle(&main_world) else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-loaded", &[("world", &main_world)]));
        return Ok(0);
    };
    let dest = plugin
        .state
        .resolve_world_destination(&main_world)
        .map(|d| d.to_location(main_handle))
        .unwrap_or(Location {
            world: main_handle,
            pos: Vec3 { x: 0.5, y: 64.0, z: 0.5 },
            yaw: 0.0,
            pitch: 0.0,
        });
    let mut moved = 0usize;
    if let Ok(positions) = Player::positions() {
        for pos in positions {
            if pos.world.index == handle.index && pos.world.generation == handle.generation {
                let _ = Player::new(pos.player).move_to(&dest);
                moved += 1;
            }
        }
    }
    let count_s = moved.to_string();
    let _ = inv.reply(&msgs.prefixed(
        "world.evacuated",
        &[("count", &count_s), ("world", &wname), ("target", &main_world)],
    ));
    Ok(1)
}

fn cmd_list_generators(plugin: &WorldMgr, inv: &Invocation<'_>) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_LISTGENERATORS) {
        return Ok(0);
    }
    let msgs = plugin.state.messages.read().clone();
    let _ = inv.reply(&msgs.prefixed("world.generators-header", &[]));
    for g in ["normal", "flat", "void", "amplified", "large_biomes"] {
        let _ = inv.reply(&parse_formatted_text(&format!("&7- &f{g}")));
    }
    Ok(1)
}

fn cmd_rejoin(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_REJOIN) {
        return Ok(0);
    }
    let Sender::Player(uuid) = inv.sender() else {
        let msg = plugin.state.messages.read().prefixed("general.player-only", &[]);
        let _ = inv.reply(&msg);
        return Ok(0);
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let Some(saved) = plugin.state.get_last_position(uuid, &wname) else {
        let _ = inv.reply(&msgs.prefixed("world.rejoin-never-visited", &[("world", &wname)]));
        return Ok(0);
    };
    let Some(handle) = plugin.state.find_loaded_handle(&wname) else {
        let _ = inv.reply(&msgs.prefixed("general.world-not-loaded", &[("world", &wname)]));
        return Ok(0);
    };
    let loc = Location {
        world: handle,
        pos: Vec3 { x: saved.x, y: saved.y, z: saved.z },
        yaw: saved.yaw,
        pitch: saved.pitch,
    };
    let _ = Player::new(uuid).move_to(&loc);
    let _ = inv.reply(&msgs.prefixed("teleport.success", &[("target", &wname)]));
    Ok(1)
}

fn cmd_advancements(
    plugin: &WorldMgr,
    inv: &Invocation<'_>,
    world_arg: Option<String>,
) -> Result<i32> {
    if !check_perm(plugin, inv, PERM_CMD_ADVANCEMENTS) {
        return Ok(0);
    }
    let Some(mode) = inv.string("mode") else {
        return Ok(0);
    };
    let msgs = plugin.state.messages.read().clone();
    let (enabled, silent, label) = match mode.to_ascii_lowercase().as_str() {
        "enable" | "enabled" | "on" | "true" => (true, false, "ENABLED"),
        "disable" | "disabled" | "off" | "false" => (false, false, "DISABLED"),
        "silent" => (true, true, "SILENT"),
        _ => {
            let _ = inv.reply(&msgs.prefixed(
                "general.invalid-value",
                &[("value", mode), ("valid", "enable, disable, silent")],
            ));
            return Ok(0);
        }
    };
    let Some(wname) = resolve_target_world_name(plugin, inv, world_arg) else {
        return Ok(0);
    };
    let canonical = plugin
        .state
        .get_world_config(&wname)
        .map(|(k, _)| k)
        .unwrap_or(wname);
    {
        let mut worlds = plugin.state.worlds.write();
        let entry = worlds.worlds.entry(canonical.clone()).or_default();
        entry.advancements_enabled = enabled;
        entry.advancements_silent = silent;
    }
    let _ = plugin.state.save_worlds();
    let _ = inv.reply(&msgs.prefixed(
        "world.advancements-set",
        &[("world", &canonical), ("value", label)],
    ));
    Ok(1)
}
