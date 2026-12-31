//! `/chunky` (aliases `/cy`, `/chunkforge`) with all 21 Chunky subcommands + `gui`.

use std::str::FromStr;
use std::sync::Arc;

use abi_support::menu::PlayerKey;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Invocation, Load, PermissionDefault, Sender, raw};

use crate::ChunkForge;
use crate::engine::{BorderSpec, PendingAction, SharedState};
use crate::gui;
use crate::patterns::{Pattern, Selection};
use crate::shapes::Shape;
use crate::storage::{TaskLifecycle, save_config};
use crate::trim_ops::{TrimRequest, delete_undo_run, find_world_handle, refresh_undo_runs, spawn_restore_job, spawn_trim_job};

/// All 21 Chunky subcommands + `gui`.
pub const SUBCOMMANDS: [&str; 22] = [
    "start",
    "pause",
    "continue",
    "cancel",
    "confirm",
    "world",
    "worldborder",
    "center",
    "spawn",
    "radius",
    "corners",
    "shape",
    "pattern",
    "selection",
    "silent",
    "quiet",
    "progress",
    "trim",
    "border",
    "reload",
    "help",
    "gui",
];

/// Registers `chunky.command` and `chunky.command.<subcmd>` permission nodes.
pub fn register_permissions(load: &mut Load<ChunkForge, Concurrent>) -> Result<()> {
    load.permission("chunkforge.command", PermissionDefault::Op)?;
    for sub in SUBCOMMANDS {
        load.permission(&format!("chunkforge.command.{sub}"), PermissionDefault::Op)?;
    }
    Ok(())
}

/// Registers metadata for `chunky.command` and wildcard `chunky.command.*` with `permcore`.
pub fn register_perm_meta() {
    use abi_support::perms::register_perm_meta as reg;
    reg("chunkforge.command", "Truy cập lệnh gốc ChunkForge", "Access base ChunkForge command", "/cf", 2);
    reg("chunkforge.command.*", "Sử dụng tất cả lệnh con ChunkForge", "Use all ChunkForge subcommands", "/cf", 2);
}

/// Registers `/cf` and `/chunkforge` command trees.
pub fn register_commands(load: &mut Load<ChunkForge, Concurrent>) -> Result<()> {
    for root in ["cf", "chunkforge"] {
        let cmd = Command::<ChunkForge, Concurrent>::literal(root)
            .requires("chunkforge.command")
            .executes(|plugin, ctx, inv| {
                let msg = dispatch_command(&plugin.state, ctx, inv, "")?;
                if !msg.is_empty() {
                    inv.reply(&Text::mini(&msg))?;
                }
                Ok(1)
            })
            .then(
                Command::<ChunkForge, Concurrent>::argument("args", ArgType::GreedyString)
                    .suggests(|_plugin, _ctx, req| Ok(suggest_args(req.remaining())))
                    .executes(|plugin, ctx, inv| {
                        let args = inv.string("args").unwrap_or("");
                        let msg = dispatch_command(&plugin.state, ctx, inv, args)?;
                        if !msg.is_empty() {
                            inv.reply(&Text::mini(&msg))?;
                        }
                        Ok(1)
                    }),
            );
        load.command(cmd)?;
    }
    Ok(())
}

fn suggest_args(remaining: &str) -> Vec<String> {
    let parts: Vec<&str> = remaining.split_whitespace().collect();
    if parts.is_empty() || (parts.len() == 1 && !remaining.ends_with(' ')) {
        let prefix = parts.first().copied().unwrap_or("").to_ascii_lowercase();
        return SUBCOMMANDS
            .iter()
            .filter(|s| s.starts_with(&prefix))
            .map(|s| (*s).to_owned())
            .collect();
    }
    let sub = parts[0].to_ascii_lowercase();
    let tail = if remaining.ends_with(' ') {
        ""
    } else {
        parts.last().copied().unwrap_or("")
    }
    .to_ascii_lowercase();
    match sub.as_str() {
        "shape" => Shape::ALL
            .iter()
            .map(|s| s.as_str())
            .filter(|s| s.starts_with(&tail))
            .map(str::to_owned)
            .collect(),
        "pattern" => Pattern::ALL
            .iter()
            .map(|p| p.as_str())
            .filter(|p| p.starts_with(&tail))
            .map(str::to_owned)
            .collect(),
        "trim" => ["list", "undo", "delete", "inside"]
            .iter()
            .filter(|s| s.starts_with(&tail))
            .map(|s| (*s).to_owned())
            .collect(),
        "border" => ["add", "remove", "list", "wrap", "bypass", "load"]
            .iter()
            .filter(|s| s.starts_with(&tail))
            .map(|s| (*s).to_owned())
            .collect(),
        "world" | "worldborder" | "start" | "pause" | "continue" | "cancel" => gui::list_loaded_worlds()
            .into_iter()
            .filter(|w| w.to_ascii_lowercase().starts_with(&tail))
            .collect(),
        _ => Vec::new(),
    }
}

/// Checks if sender holds `chunkforge.command.<subcmd>` or `chunkforge.command.*` (only console passes unconditionally).
fn has_subcmd_perm(inv: &Invocation<'_>, subcmd: &str) -> bool {
    match inv.sender() {
        Sender::Player(uuid) => {
            let node = format!("chunkforge.command.{subcmd}");
            raw::commands::has_permission(uuid, &node).unwrap_or(false)
                || raw::commands::has_permission(uuid, "chunkforge.command.*").unwrap_or(false)
        }
        Sender::Console => true,
        _ => false,
    }
}

fn current_world_name(world_handle: Option<soulshale_plugin::abi::WorldHandle>) -> Option<String> {
    let wh = world_handle?;
    let mut name = None;
    let _ = World(wh).info(|info| {
        // SAFETY: host string valid during info callback.
        let s = unsafe {
            if info.folder.len == 0 || info.folder.ptr.is_null() {
                ""
            } else {
                std::str::from_utf8(std::slice::from_raw_parts(info.folder.ptr, info.folder.len))
                    .unwrap_or("")
            }
        };
        if !s.is_empty() {
            name = Some(s.to_owned());
        }
    });
    name
}

fn dispatch_command(
    state: &Arc<SharedState>,
    ctx: &Ctx<'_>,
    inv: &Invocation<'_>,
    raw_args: &str,
) -> Result<String> {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let sub = tokens.first().copied().unwrap_or("help").to_ascii_lowercase();
    let rest = if tokens.len() > 1 { &tokens[1..] } else { &[] };

    if sub != "help" && !has_subcmd_perm(inv, &sub) {
        return Ok(state.i18n.get("errors.no_perm", &[("sub", &sub)]));
    }

    // Special context-aware commands.
    if sub == "gui" {
        return match inv.sender() {
            Sender::Player(player) => {
                let st = Arc::clone(state);
                let _ = scheduler::run_on(Owner::of_entity(player), 0, move |pctx| {
                    let _ = gui::open_main_menu(&st, pctx, player);
                    Ok(())
                });
                Ok(String::new())
            }
            _ => Ok(state.i18n.raw("errors.gui_players_only")),
        };
    }

    if sub == "worldborder" {
        let world_name = rest
            .first()
            .copied()
            .map(str::to_owned)
            .or_else(|| Some(state.selection.read().world.clone()))
            .unwrap_or_else(|| "world".to_owned());
        if let Some(world) = find_world_handle(&world_name) {
            // Try current owner directly when it matches, otherwise schedule on Owner::World
            // to avoid WrongOwner when invoked from console or another world.
            if let Ok(border) = raw::worlds::border(ctx, world.0) {
                let mut sel = state.selection.write();
                sel.world = world_name.clone();
                sel.center_x = border.center_x;
                sel.center_z = border.center_z;
                sel.radius_x = border.diameter * 0.5;
                sel.radius_z = border.diameter * 0.5;
                let cx_s = format!("{:.0}", border.center_x);
                let cz_s = format!("{:.0}", border.center_z);
                let r_s = format!("{:.0}", border.diameter * 0.5);
                return Ok(state.i18n.get(
                    "cmd.worldborder.set",
                    &[
                        ("world", &world_name),
                        ("cx", &cx_s),
                        ("cz", &cz_s),
                        ("radius", &r_s),
                    ],
                ));
            }
            let st = Arc::clone(state);
            let sender = inv.sender();
            let wn = world_name.clone();
            let _ = scheduler::run_on(Owner::World(world.0), 0, move |wctx| {
                let msg = match raw::worlds::border(wctx, world.0) {
                    Ok(border) => {
                        let mut sel = st.selection.write();
                        sel.world = wn.clone();
                        sel.center_x = border.center_x;
                        sel.center_z = border.center_z;
                        sel.radius_x = border.diameter * 0.5;
                        sel.radius_z = border.diameter * 0.5;
                        let cx_s = format!("{:.0}", border.center_x);
                        let cz_s = format!("{:.0}", border.center_z);
                        let r_s = format!("{:.0}", border.diameter * 0.5);
                        st.i18n.get(
                            "cmd.worldborder.set",
                            &[
                                ("world", &wn),
                                ("cx", &cx_s),
                                ("cz", &cz_s),
                                ("radius", &r_s),
                            ],
                        )
                    }
                    Err(_) => st
                        .i18n
                        .get("errors.worldborder_read_failed", &[("world", &wn)]),
                };
                if let Sender::Player(u) = sender {
                    let _ = Player::new(u).send(Text::mini(&msg));
                } else {
                    soulshale_plugin::info!("{msg}");
                }
                Ok(())
            });
            return Ok(String::new());
        }
        return Ok(state
            .i18n
            .get("errors.worldborder_read_failed", &[("world", &world_name)]));
    }

    if sub == "spawn" {
        let world_name = state.selection.read().world.clone();
        if let Some(world) = find_world_handle(&world_name) {
            if let Ok(spawn) = ctx.world(world.0).spawn_point() {
                let mut sel = state.selection.write();
                sel.center_x = spawn.pos.x;
                sel.center_z = spawn.pos.z;
                let cx_s = format!("{:.0}", spawn.pos.x);
                let cz_s = format!("{:.0}", spawn.pos.z);
                return Ok(state.i18n.get(
                    "cmd.spawn.set",
                    &[("world", &world_name), ("cx", &cx_s), ("cz", &cz_s)],
                ));
            }
            let st = Arc::clone(state);
            let sender = inv.sender();
            let wn = world_name.clone();
            let _ = scheduler::run_on(Owner::World(world.0), 0, move |wctx| {
                let msg = match wctx.world(world.0).spawn_point() {
                    Ok(spawn) => {
                        let mut sel = st.selection.write();
                        sel.center_x = spawn.pos.x;
                        sel.center_z = spawn.pos.z;
                        let cx_s = format!("{:.0}", spawn.pos.x);
                        let cz_s = format!("{:.0}", spawn.pos.z);
                        st.i18n.get(
                            "cmd.spawn.set",
                            &[("world", &wn), ("cx", &cx_s), ("cz", &cz_s)],
                        )
                    }
                    Err(_) => st
                        .i18n
                        .get("errors.spawn_read_failed", &[("world", &wn)]),
                };
                if let Sender::Player(u) = sender {
                    let _ = Player::new(u).send(Text::mini(&msg));
                } else {
                    soulshale_plugin::info!("{msg}");
                }
                Ok(())
            });
            return Ok(String::new());
        }
        return Ok(state
            .i18n
            .get("errors.spawn_read_failed", &[("world", &world_name)]));
    }

    if sub == "center" && rest.is_empty() {
        let pos = inv.position();
        let mut sel = state.selection.write();
        if let Some(wname) = current_world_name(inv.world()) {
            sel.world = wname;
        }
        sel.center_x = pos.x;
        sel.center_z = pos.z;
        let cx_s = format!("{:.0}", pos.x);
        let cz_s = format!("{:.0}", pos.z);
        return Ok(state.i18n.get(
            "cmd.center.set_here",
            &[("cx", &cx_s), ("cz", &cz_s), ("world", &sel.world)],
        ));
    }

    if sub == "border" && rest.first().is_some_and(|a| a.eq_ignore_ascii_case("bypass")) {
        return match inv.sender() {
            Sender::Player(uuid) => {
                let mut bypass = state.border_bypass.write();
                let key = PlayerKey::from(uuid);
                let enabled = if bypass.contains(&key) {
                    bypass.remove(&key);
                    false
                } else {
                    bypass.insert(key);
                    true
                };
                let state_s = if enabled {
                    state.i18n.raw("cmd.state_enabled")
                } else {
                    state.i18n.raw("cmd.state_disabled")
                };
                Ok(state.i18n.get("cmd.border.bypass", &[("state", &state_s)]))
            }
            _ => Ok(state.i18n.raw("errors.border_bypass_players_only")),
        };
    }

    Ok(dispatch_pure(state, &sub, rest))
}

/// Pure command dispatcher (testable without a live Soulshale host).
pub fn dispatch_pure(state: &Arc<SharedState>, sub: &str, args: &[&str]) -> String {
    match sub {
        "start" => handle_start(state, args),
        "pause" => match state.pause_task(args.first().copied()) {
            Ok(msg) => state.i18n.get("cmd.ok", &[("msg", &msg)]),
            Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
        },
        "continue" => match state.continue_task(args.first().copied()) {
            Ok(msg) => state.i18n.get("cmd.ok", &[("msg", &msg)]),
            Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
        },
        "cancel" => {
            if let Some(w) = args.first().copied() {
                state.queue_confirm(PendingAction::CancelWorld(w.to_owned()));
                state.i18n.get("cmd.cancel.confirm_world", &[("world", w)])
            } else {
                state.queue_confirm(PendingAction::CancelAll);
                state.i18n.raw("cmd.cancel.confirm_all")
            }
        }
        "confirm" => match state.confirm_pending() {
            Ok(msg) => state.i18n.get("cmd.ok", &[("msg", &msg)]),
            Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
        },
        "world" => {
            let Some(world) = args.first().copied() else {
                let w = state.selection.read().world.clone();
                return state.i18n.get("cmd.world.current", &[("world", &w)]);
            };
            state.selection.write().world = world.to_owned();
            state.i18n.get("cmd.world.changed", &[("world", world)])
        }
        "worldborder" => {
            let w = args.first().copied().unwrap_or("world");
            state
                .i18n
                .get("errors.worldborder_live_only", &[("world", w)])
        }
        "center" => handle_center(state, args),
        "spawn" => state.i18n.raw("errors.spawn_live_only"),
        "radius" => handle_radius(state, args),
        "corners" => handle_corners(state, args),
        "shape" => handle_shape(state, args),
        "pattern" => handle_pattern(state, args),
        "selection" => format_selection(state, &state.selection.read()),
        "silent" => {
            let mut cfg = state.config.write();
            cfg.silent = !cfg.silent;
            let val = cfg.silent;
            let _ = save_config(&state.data_dir, &cfg);
            let state_s = if val {
                state.i18n.raw("cmd.state_enabled")
            } else {
                state.i18n.raw("cmd.state_disabled")
            };
            state.i18n.get("cmd.silent.toggled", &[("state", &state_s)])
        }
        "quiet" => {
            let Some(raw_secs) = args.first() else {
                let secs = state.config.read().quiet_interval.to_string();
                return state.i18n.get("cmd.quiet.current", &[("secs", &secs)]);
            };
            match raw_secs.parse::<u64>() {
                Ok(secs) => {
                    let mut cfg = state.config.write();
                    cfg.quiet_interval = secs.max(1);
                    let _ = save_config(&state.data_dir, &cfg);
                    let secs_s = cfg.quiet_interval.to_string();
                    state.i18n.get("cmd.quiet.set", &[("secs", &secs_s)])
                }
                Err(_) => state
                    .i18n
                    .get("errors.invalid_interval", &[("value", raw_secs)]),
            }
        }
        "progress" => format_progress(state),
        "trim" => handle_trim(state, args),
        "border" => handle_border(state, args),
        "reload" => {
            state.reload_config();
            state.i18n.raw("cmd.reload.ok")
        }
        "help" => format_help(state, args.first().copied()),
        "gui" => state.i18n.raw("errors.gui_ingame_only"),
        other => state
            .i18n
            .get("errors.unknown_subcommand", &[("sub", other)]),
    }
}

fn handle_start(state: &Arc<SharedState>, args: &[&str]) -> String {
    let mut sel = state.selection.read().clone();
    // Optional inline form: /chunky start [world] [shape] [cx cz] [rx [rz]]
    if !args.is_empty() {
        sel.world = args[0].to_owned();
    }
    if args.len() >= 2 {
        match Shape::from_str(args[1]) {
            Ok(s) => sel.shape = s,
            Err(e) => return state.i18n.get("errors.generic", &[("error", &e)]),
        }
    }
    if args.len() >= 4 {
        let (Ok(cx), Ok(cz)) = (args[2].parse::<f64>(), args[3].parse::<f64>()) else {
            return state.i18n.raw("errors.invalid_center");
        };
        if !cx.is_finite() || !cz.is_finite() {
            return state.i18n.raw("errors.invalid_center");
        }
        sel.center_x = cx;
        sel.center_z = cz;
    }
    if args.len() >= 5 {
        let Ok(rx) = args[4].parse::<f64>() else {
            return state
                .i18n
                .get("errors.invalid_radius", &[("value", args[4])]);
        };
        if !rx.is_finite() {
            return state
                .i18n
                .get("errors.invalid_radius", &[("value", args[4])]);
        }
        sel.radius_x = rx.abs();
        sel.radius_z = args
            .get(5)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .map(f64::abs)
            .unwrap_or(sel.radius_x);
    }

    *state.selection.write() = sel.clone();
    match state.start_task(sel) {
        Ok(msg) => state.i18n.get("cmd.ok", &[("msg", &msg)]),
        Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
    }
}

fn handle_center(state: &Arc<SharedState>, args: &[&str]) -> String {
    if args.len() < 2 {
        let sel = state.selection.read();
        let cx_s = format!("{:.0}", sel.center_x);
        let cz_s = format!("{:.0}", sel.center_z);
        return state
            .i18n
            .get("cmd.center.current", &[("cx", &cx_s), ("cz", &cz_s)]);
    }
    let (Ok(x), Ok(z)) = (args[0].parse::<f64>(), args[1].parse::<f64>()) else {
        return state.i18n.raw("errors.invalid_center_usage");
    };
    if !x.is_finite() || !z.is_finite() {
        return state.i18n.raw("errors.invalid_center_usage");
    }
    let mut sel = state.selection.write();
    sel.center_x = x;
    sel.center_z = z;
    let cx_s = format!("{x:.0}");
    let cz_s = format!("{z:.0}");
    state
        .i18n
        .get("cmd.center.changed", &[("cx", &cx_s), ("cz", &cz_s)])
}

fn handle_radius(state: &Arc<SharedState>, args: &[&str]) -> String {
    let Some(rx_raw) = args.first().copied() else {
        let sel = state.selection.read();
        let rx_s = format!("{:.0}", sel.radius_x);
        let rz_s = format!("{:.0}", sel.radius_z);
        return state
            .i18n
            .get("cmd.radius.current", &[("rx", &rx_s), ("rz", &rz_s)]);
    };
    let mut sel = state.selection.write();
    let parse_rad = |s: &str, cur: f64| -> std::result::Result<f64, String> {
        let val = if let Some(delta) = s.strip_prefix('+') {
            delta.parse::<f64>().map(|d| (cur + d).max(0.0)).map_err(|_| s.to_owned())?
        } else if let Some(delta) = s.strip_prefix('-') {
            delta.parse::<f64>().map(|d| (cur - d).max(0.0)).map_err(|_| s.to_owned())?
        } else {
            s.parse::<f64>().map(|v| v.max(0.0)).map_err(|_| s.to_owned())?
        };
        if !val.is_finite() {
            return Err(s.to_owned());
        }
        Ok(val)
    };
    match parse_rad(rx_raw, sel.radius_x) {
        Ok(rx) => sel.radius_x = rx,
        Err(bad) => return state.i18n.get("errors.invalid_radius", &[("value", &bad)]),
    }
    if let Some(rz_raw) = args.get(1).copied() {
        match parse_rad(rz_raw, sel.radius_z) {
            Ok(rz) => sel.radius_z = rz,
            Err(bad) => return state.i18n.get("errors.invalid_z_radius", &[("value", &bad)]),
        }
    } else {
        sel.radius_z = sel.radius_x;
    }
    let rx_s = format!("{:.0}", sel.radius_x);
    let rz_s = format!("{:.0}", sel.radius_z);
    state
        .i18n
        .get("cmd.radius.changed", &[("rx", &rx_s), ("rz", &rz_s)])
}

fn handle_corners(state: &Arc<SharedState>, args: &[&str]) -> String {
    if args.len() < 4 {
        return state.i18n.raw("errors.corners_usage");
    }
    let (Ok(x1), Ok(z1), Ok(x2), Ok(z2)) = (
        args[0].parse::<f64>(),
        args[1].parse::<f64>(),
        args[2].parse::<f64>(),
        args[3].parse::<f64>(),
    ) else {
        return state.i18n.raw("errors.invalid_corners");
    };
    if !x1.is_finite() || !z1.is_finite() || !x2.is_finite() || !z2.is_finite() {
        return state.i18n.raw("errors.invalid_corners");
    }
    let mut sel = state.selection.write();
    sel.set_corners(x1, z1, x2, z2);
    let cx_s = format!("{:.0}", sel.center_x);
    let cz_s = format!("{:.0}", sel.center_z);
    let rx_s = format!("{:.0}", sel.radius_x);
    let rz_s = format!("{:.0}", sel.radius_z);
    let shape_s = sel.shape.to_string();
    state.i18n.get(
        "cmd.corners.applied",
        &[
            ("cx", &cx_s),
            ("cz", &cz_s),
            ("rx", &rx_s),
            ("rz", &rz_s),
            ("shape", &shape_s),
        ],
    )
}

fn handle_shape(state: &Arc<SharedState>, args: &[&str]) -> String {
    let Some(raw_shape) = args.first().copied() else {
        let shape_s = state.selection.read().shape.to_string();
        return state.i18n.get("cmd.shape.current", &[("shape", &shape_s)]);
    };
    match Shape::from_str(raw_shape) {
        Ok(s) => {
            state.selection.write().shape = s;
            let shape_s = s.to_string();
            state.i18n.get("cmd.shape.changed", &[("shape", &shape_s)])
        }
        Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
    }
}

fn handle_pattern(state: &Arc<SharedState>, args: &[&str]) -> String {
    let Some(raw_pat) = args.first().copied() else {
        let pat_s = state.selection.read().pattern.to_string();
        return state
            .i18n
            .get("cmd.pattern.current", &[("pattern", &pat_s)]);
    };
    match Pattern::from_str(raw_pat) {
        Ok(p) => {
            let mut sel = state.selection.write();
            sel.pattern = p;
            if p == Pattern::Csv && let Some(path) = args.get(1) {
                let raw_path = std::path::Path::new(path);
                let base = state.data_dir.canonicalize().unwrap_or_else(|_| state.data_dir.clone());
                let candidate = if raw_path.is_absolute() {
                    raw_path.to_path_buf()
                } else {
                    base.join(raw_path)
                };
                match candidate.canonicalize() {
                    Ok(canon) if canon.starts_with(&base) && canon.is_file() => {
                        sel.csv_path = Some(canon.to_string_lossy().to_string());
                    }
                    _ => {
                        return state.i18n.get(
                            "errors.generic",
                            &[("error", "CSV path must be an existing file inside plugins/chunkforge")],
                        );
                    }
                }
            }
            let pat_s = p.to_string();
            state
                .i18n
                .get("cmd.pattern.changed", &[("pattern", &pat_s)])
        }
        Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
    }
}

fn handle_trim(state: &Arc<SharedState>, args: &[&str]) -> String {
    if let Some(sub) = args.first().copied() {
        if sub.eq_ignore_ascii_case("list") {
            let world = args
                .get(1)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            return match refresh_undo_runs(state, &world) {
                Ok(runs) if runs.is_empty() => state
                    .i18n
                    .get("cmd.trim.list_empty", &[("world", &world)]),
                Ok(runs) => {
                    let mut lines = vec![
                        state
                            .i18n
                            .get("cmd.trim.list_header", &[("world", &world)]),
                    ];
                    for r in runs.iter().take(10) {
                        let bytes_s = r.bytes.to_string();
                        lines.push(state.i18n.get(
                            "cmd.trim.list_entry",
                            &[("run_id", &r.run_id), ("bytes", &bytes_s)],
                        ));
                    }
                    lines.join("\n")
                }
                Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
            };
        }
        if sub.eq_ignore_ascii_case("undo") {
            let Some(run_id) = args.get(1).copied() else {
                return state.i18n.raw("errors.trim_undo_usage");
            };
            let world = args
                .get(2)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            return match spawn_restore_job(Arc::clone(state), world.clone(), run_id.to_owned()) {
                Ok(()) => state
                    .i18n
                    .get("cmd.trim.undo_started", &[("run_id", run_id), ("world", &world)]),
                Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
            };
        }
        if sub.eq_ignore_ascii_case("delete") {
            let Some(run_id) = args.get(1).copied() else {
                return state.i18n.raw("errors.trim_delete_usage");
            };
            let world = args
                .get(2)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            return match delete_undo_run(state, &world, run_id) {
                Ok(()) => state
                    .i18n
                    .get("cmd.trim.deleted", &[("run_id", run_id), ("world", &world)]),
                Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
            };
        }
    }

    let mut sel = state.selection.read().clone();
    let cfg = state.config.read().clone();
    let mut inside = false;
    let mut max_inhabited = cfg.trim_default_max_inhabited;

    let mut idx = 0;
    if args.get(idx).is_some_and(|a| a.eq_ignore_ascii_case("inside")) {
        inside = true;
        idx += 1;
    }
    if let Some(w) = args.get(idx).copied() {
        sel.world = w.to_owned();
        idx += 1;
    }
    if let Some(s_str) = args.get(idx).copied()
        && let Ok(s) = Shape::from_str(s_str)
    {
        sel.shape = s;
        idx += 1;
    }
    if args.len() >= idx + 2
        && let (Ok(cx), Ok(cz)) = (args[idx].parse::<f64>(), args[idx + 1].parse::<f64>())
    {
        sel.center_x = cx;
        sel.center_z = cz;
        idx += 2;
    }
    if let Some(rx) = args.get(idx).and_then(|s| s.parse::<f64>().ok()) {
        sel.radius_x = rx.abs();
        sel.radius_z = rx.abs();
        idx += 1;
        if let Some(rz) = args.get(idx).and_then(|s| s.parse::<f64>().ok()) {
            sel.radius_z = rz.abs();
            idx += 1;
        }
    }
    if let Some(inh) = args.get(idx).and_then(|s| s.parse::<i64>().ok()) {
        max_inhabited = inh.max(0);
    }

    let req = TrimRequest {
        selection: sel.clone(),
        max_inhabited_ticks: max_inhabited,
        inside,
        protect_radius: cfg.trim_protect_radius,
        spawn_radius: cfg.trim_spawn_radius,
        backup_before_trim: true,
    };
    match spawn_trim_job(Arc::clone(state), req) {
        Ok(()) => {
            let mode_s = if inside {
                state.i18n.raw("cmd.trim.mode_inside")
            } else {
                state.i18n.raw("cmd.trim.mode_outside")
            };
            let shape_s = sel.shape.to_string();
            let cx_s = format!("{:.0}", sel.center_x);
            let cz_s = format!("{:.0}", sel.center_z);
            let rx_s = format!("{:.0}", sel.radius_x);
            let rz_s = format!("{:.0}", sel.radius_z);
            let inh_s = max_inhabited.to_string();
            state.i18n.get(
                "cmd.trim.started",
                &[
                    ("mode", &mode_s),
                    ("world", &sel.world),
                    ("shape", &shape_s),
                    ("cx", &cx_s),
                    ("cz", &cz_s),
                    ("rx", &rx_s),
                    ("rz", &rz_s),
                    ("max_inhabited", &inh_s),
                ],
            )
        }
        Err(e) => state.i18n.get("errors.generic", &[("error", &e)]),
    }
}

fn handle_border(state: &Arc<SharedState>, args: &[&str]) -> String {
    let action = args.first().copied().unwrap_or("list").to_ascii_lowercase();
    match action.as_str() {
        "add" => {
            let sel = state.selection.read().clone();
            let spec = BorderSpec {
                world: sel.world.clone(),
                shape: sel.shape,
                center_x: sel.center_x,
                center_z: sel.center_z,
                radius_x: sel.radius_x,
                radius_z: sel.radius_z,
                wrap: false,
            };
            state.borders.write().insert(sel.world.clone(), spec);
            state.i18n.get("cmd.border.added", &[("world", &sel.world)])
        }
        "remove" => {
            let world = args
                .get(1)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            if state.borders.write().remove(&world).is_some() {
                state.i18n.get("cmd.border.removed", &[("world", &world)])
            } else {
                state
                    .i18n
                    .get("errors.border_none_for_world", &[("world", &world)])
            }
        }
        "wrap" => {
            let world = args
                .get(1)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            let mut borders = state.borders.write();
            if let Some(b) = borders.get_mut(&world) {
                b.wrap = !b.wrap;
                let state_s = if b.wrap {
                    state.i18n.raw("cmd.state_enabled")
                } else {
                    state.i18n.raw("cmd.state_disabled")
                };
                state
                    .i18n
                    .get("cmd.border.wrap", &[("world", &world), ("state", &state_s)])
            } else {
                state
                    .i18n
                    .get("errors.border_not_found", &[("world", &world)])
            }
        }
        "load" => {
            let world = args
                .get(1)
                .copied()
                .map(str::to_owned)
                .unwrap_or_else(|| state.selection.read().world.clone());
            if let Some(b) = state.borders.read().get(&world).cloned() {
                let mut sel = state.selection.write();
                sel.world = b.world;
                sel.shape = b.shape;
                sel.center_x = b.center_x;
                sel.center_z = b.center_z;
                sel.radius_x = b.radius_x;
                sel.radius_z = b.radius_z;
                state.i18n.get("cmd.border.loaded", &[("world", &world)])
            } else {
                state
                    .i18n
                    .get("errors.border_not_found", &[("world", &world)])
            }
        }
        _ => {
            let borders = state.borders.read();
            if borders.is_empty() {
                return state.i18n.raw("cmd.border.list_empty");
            }
            let mut lines = vec![state.i18n.raw("cmd.border.list_header")];
            for b in borders.values() {
                let shape_s = b.shape.to_string();
                let cx_s = format!("{:.0}", b.center_x);
                let cz_s = format!("{:.0}", b.center_z);
                let rx_s = format!("{:.0}", b.radius_x);
                let rz_s = format!("{:.0}", b.radius_z);
                let wrap_s = b.wrap.to_string();
                lines.push(state.i18n.get(
                    "cmd.border.list_entry",
                    &[
                        ("world", &b.world),
                        ("shape", &shape_s),
                        ("cx", &cx_s),
                        ("cz", &cz_s),
                        ("rx", &rx_s),
                        ("rz", &rz_s),
                        ("wrap", &wrap_s),
                    ],
                ));
            }
            lines.join("\n")
        }
    }
}

fn format_selection(state: &SharedState, sel: &Selection) -> String {
    let total = sel.count_chunks(0).to_string();
    let shape_s = sel.shape.to_string();
    let pat_s = sel.pattern.to_string();
    let cx_s = format!("{:.0}", sel.center_x);
    let cz_s = format!("{:.0}", sel.center_z);
    let rx_s = format!("{:.0}", sel.radius_x);
    let rz_s = format!("{:.0}", sel.radius_z);
    state.i18n.get(
        "cmd.selection",
        &[
            ("world", &sel.world),
            ("shape", &shape_s),
            ("pattern", &pat_s),
            ("cx", &cx_s),
            ("cz", &cz_s),
            ("rx", &rx_s),
            ("rz", &rz_s),
            ("total", &total),
        ],
    )
}

fn format_progress(state: &SharedState) -> String {
    let tasks = state.tasks.read();
    if tasks.is_empty() {
        return state.i18n.raw("cmd.progress.empty");
    }
    let mut lines = vec![state.i18n.raw("cmd.progress.header")];
    for t in tasks.values() {
        let color = match t.record.state {
            TaskLifecycle::Running => "green",
            TaskLifecycle::Paused => "yellow",
            TaskLifecycle::Completed => "aqua",
            TaskLifecycle::Cancelled => "red",
        };
        let percent_s = format!("{:.2}", t.record.percent());
        let proc_s = t.record.processed.to_string();
        let tot_s = t.record.total.to_string();
        let rate_s = format!("{:.1}", t.record.rate_cps);
        let eta_s = SharedState::format_eta(t.record.eta_secs());
        lines.push(state.i18n.get(
            "cmd.progress.entry",
            &[
                ("world", &t.record.world),
                ("color", color),
                ("state", t.record.state.as_str()),
                ("percent", &percent_s),
                ("processed", &proc_s),
                ("total", &tot_s),
                ("rate", &rate_s),
                ("eta", &eta_s),
            ],
        ));
    }
    lines.join("\n")
}

fn format_help(state: &SharedState, topic: Option<&str>) -> String {
    if let Some(t) = topic {
        return state.i18n.get("help.topic", &[("topic", t)]);
    }
    [
        state.i18n.raw("help.header"),
        state.i18n.raw("help.gui"),
        state.i18n.raw("help.start"),
        state.i18n.raw("help.lifecycle"),
        state.i18n.raw("help.world"),
        state.i18n.raw("help.area"),
        state.i18n.raw("help.shape"),
        state.i18n.raw("help.pattern"),
        state.i18n.raw("help.misc"),
        state.i18n.raw("help.trim"),
        state.i18n.raw("help.border"),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_21_subcommands_plus_gui_are_registered() {
        assert_eq!(SUBCOMMANDS.len(), 22);
        let expected = [
            "start", "pause", "continue", "cancel", "confirm", "world", "worldborder", "center",
            "spawn", "radius", "corners", "shape", "pattern", "selection", "silent", "quiet",
            "progress", "trim", "border", "reload", "help", "gui",
        ];
        for name in expected {
            assert!(SUBCOMMANDS.contains(&name), "missing subcommand {name}");
        }
    }

    #[test]
    fn pure_command_dispatch_covers_selection_and_lifecycle() {
        let dir = std::env::temp_dir().join(format!("chunkforge_cmd_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = SharedState::new(dir.clone());

        assert!(dispatch_pure(&state, "world", &["world_nether"]).contains("world_nether"));
        assert!(dispatch_pure(&state, "shape", &["star"]).contains("star"));
        assert!(dispatch_pure(&state, "pattern", &["spiral"]).contains("spiral"));
        assert!(dispatch_pure(&state, "center", &["100", "-200"]).contains("100"));
        assert!(dispatch_pure(&state, "radius", &["128"]).contains("128"));
        assert!(dispatch_pure(&state, "radius", &["+64"]).contains("192"));
        assert!(dispatch_pure(&state, "selection", &[]).contains("star"));
        assert!(dispatch_pure(&state, "quiet", &["3"]).contains("3s"));
        assert!(dispatch_pure(&state, "silent", &[]).contains("enabled"));
        assert!(dispatch_pure(&state, "border", &["add"]).contains("Added"));
        assert!(dispatch_pure(&state, "border", &["wrap"]).contains("enabled"));
        assert!(dispatch_pure(&state, "border", &["list"]).contains("world_nether"));

        assert!(dispatch_pure(&state, "start", &[]).contains("started"));
        assert!(dispatch_pure(&state, "progress", &[]).contains("running"));
        assert!(dispatch_pure(&state, "pause", &[]).contains("Paused"));
        assert!(dispatch_pure(&state, "continue", &[]).contains("Continued"));
        assert!(dispatch_pure(&state, "cancel", &[]).contains("confirm"));
        assert!(dispatch_pure(&state, "confirm", &[]).contains("Cancelled"));

        assert!(dispatch_pure(&state, "corners", &["-50", "-50", "50", "50"]).contains("square"));
        assert!(dispatch_pure(&state, "reload", &[]).contains("reloaded"));
        assert!(dispatch_pure(&state, "help", &[]).contains("cf gui"));
        assert!(dispatch_pure(&state, "gui", &[]).contains("in-game"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
