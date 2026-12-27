//! In-game `/chunky gui` (`minecraft:generic_9x6`) built on `soulshale.inventories`
//! and `abi_support::OpenMenuTracker`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Player, Uuid, World,
    event, raw,
};

use crate::ChunkForge;
use crate::engine::SharedState;
use crate::storage::{TaskLifecycle, UndoRunJson};
use crate::trim_ops::{TrimRequest, delete_undo_run, find_world_handle, refresh_undo_runs, spawn_restore_job, spawn_trim_job};

const MENU_TYPE: &str = "minecraft:generic_9x6";
const MENU_ID_MAIN: &str = "chunkforge_main";
const MENU_ID_TRIM: &str = "chunkforge_trim";

/// Active view shown in a player's ChunkForge menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuView {
    Main,
    TrimUndo,
}

/// Per-player open GUI session state stored in [`abi_support::OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GuiSession {
    pub view: MenuView,
    pub selected_world: String,
    pub confirm_cancel_at: Option<Instant>,
    pub confirm_trim_at: Option<Instant>,
    pub cached_worlds: Vec<String>,
    pub cached_runs: Vec<UndoRunJson>,
}

/// Outcome returned by pure click dispatch (easy to unit-test).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuiAction {
    None,
    Refresh,
    SwitchView(MenuView),
    Close,
    SetWorldBorder(String),
    SetCenterSpawn(String),
    SetCenterHere(String),
    Message(String),
}

/// Subscribes to inventory click/drag/close and player quit events.
pub fn register_events(load: &mut Load<ChunkForge, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.state.gui_menus.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        LockedSlots::top(54).guard_click(e);
        if e.slot() < 0 || e.slot() >= 54 {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let is_right = e.button() == 1;
        let is_shift = e.click() == click::QUICK_MOVE;

        let Some(mut session) = plugin.state.gui_menus.get_cloned(player).map(|s| s.data) else {
            return Ok(());
        };

        let action = apply_gui_click(&plugin.state, &mut session, slot, is_shift, is_right);
        let _ = plugin.state.gui_menus.with_session_mut(player, |s| {
            s.data = session.clone();
        });

        let defer_render = |sess: GuiSession| {
            let st = std::sync::Arc::clone(&plugin.state);
            abi_support::menu::defer_on_player(player, move |pctx| {
                let _ = render_current_view(&st, pctx, player, &sess);
                Ok(())
            });
        };

        match action {
            GuiAction::None => {}
            GuiAction::Refresh => {
                defer_render(session);
            }
            GuiAction::SwitchView(view) => {
                session.view = view;
                if view == MenuView::TrimUndo {
                    session.cached_runs = refresh_undo_runs(&plugin.state, &session.selected_world)
                        .unwrap_or_default();
                }
                let _ = plugin.state.gui_menus.with_session_mut(player, |s| {
                    s.data = session.clone();
                });
                let st = std::sync::Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player, move |pctx| {
                    let _ = open_view(&st, pctx, player, session);
                    Ok(())
                });
            }
            GuiAction::Close => {
                plugin.state.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
            }
            GuiAction::SetWorldBorder(world_name) => {
                if let Some(w) = find_world_handle(&world_name) {
                    if let Ok(border) = raw::worlds::border(ctx, w.0) {
                        let mut sel = plugin.state.selection.write();
                        sel.world = world_name.clone();
                        sel.center_x = border.center_x;
                        sel.center_z = border.center_z;
                        sel.radius_x = border.diameter * 0.5;
                        sel.radius_z = border.diameter * 0.5;
                        let r_s = format!("{:.0}", border.diameter * 0.5);
                        let msg = plugin.state.i18n.get(
                            "gui.worldborder_set",
                            &[("world", &world_name), ("radius", &r_s)],
                        );
                        let _ = Player::new(player).send(Text::mini(&msg));
                        defer_render(session);
                    } else {
                        let st = Arc::clone(&plugin.state);
                        let wn = world_name.clone();
                        let sess = session.clone();
                        let _ = scheduler::run_on(Owner::World(w.0), 0, move |wctx| {
                            if let Ok(border) = raw::worlds::border(wctx, w.0) {
                                let mut sel = st.selection.write();
                                sel.world = wn.clone();
                                sel.center_x = border.center_x;
                                sel.center_z = border.center_z;
                                sel.radius_x = border.diameter * 0.5;
                                sel.radius_z = border.diameter * 0.5;
                                let r_s = format!("{:.0}", border.diameter * 0.5);
                                let msg = st.i18n.get(
                                    "gui.worldborder_set",
                                    &[("world", &wn), ("radius", &r_s)],
                                );
                                let _ = Player::new(player).send(Text::mini(&msg));
                            }
                            abi_support::menu::defer_on_player(player, move |pctx| {
                                let _ = render_current_view(&st, pctx, player, &sess);
                                Ok(())
                            });
                            Ok(())
                        });
                    }
                } else {
                    defer_render(session);
                }
            }
            GuiAction::SetCenterSpawn(world_name) => {
                if let Some(w) = find_world_handle(&world_name) {
                    if let Ok(spawn) = ctx.world(w.0).spawn_point() {
                        let mut sel = plugin.state.selection.write();
                        sel.center_x = spawn.pos.x;
                        sel.center_z = spawn.pos.z;
                        let cx_s = format!("{:.0}", spawn.pos.x);
                        let cz_s = format!("{:.0}", spawn.pos.z);
                        let msg = plugin.state.i18n.get(
                            "gui.center_spawn",
                            &[("cx", &cx_s), ("cz", &cz_s)],
                        );
                        let _ = Player::new(player).send(Text::mini(&msg));
                        defer_render(session);
                    } else {
                        let st = Arc::clone(&plugin.state);
                        let sess = session.clone();
                        let _ = scheduler::run_on(Owner::World(w.0), 0, move |wctx| {
                            if let Ok(spawn) = wctx.world(w.0).spawn_point() {
                                let mut sel = st.selection.write();
                                sel.center_x = spawn.pos.x;
                                sel.center_z = spawn.pos.z;
                                let cx_s = format!("{:.0}", spawn.pos.x);
                                let cz_s = format!("{:.0}", spawn.pos.z);
                                let msg = st.i18n.get(
                                    "gui.center_spawn",
                                    &[("cx", &cx_s), ("cz", &cz_s)],
                                );
                                let _ = Player::new(player).send(Text::mini(&msg));
                            }
                            abi_support::menu::defer_on_player(player, move |pctx| {
                                let _ = render_current_view(&st, pctx, player, &sess);
                                Ok(())
                            });
                            Ok(())
                        });
                    }
                } else {
                    defer_render(session);
                }
            }
            GuiAction::SetCenterHere(world_name) => {
                if let Ok(loc) = ctx.player(player).location() {
                    let mut sel = plugin.state.selection.write();
                    sel.world = world_name;
                    sel.center_x = loc.pos.x;
                    sel.center_z = loc.pos.z;
                    let cx_s = format!("{:.0}", loc.pos.x);
                    let cz_s = format!("{:.0}", loc.pos.z);
                    let msg = plugin.state.i18n.get(
                        "gui.center_here",
                        &[("cx", &cx_s), ("cz", &cz_s)],
                    );
                    let _ = Player::new(player).send(Text::mini(&msg));
                }
                defer_render(session);
            }
            GuiAction::Message(msg) => {
                let _ = Player::new(player).send(Text::mini(&msg));
                defer_render(session);
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if plugin.state.gui_menus.matches_menu_type(e.player(), e.menu_type()) {
            LockedSlots::top(54).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        plugin
            .state
            .gui_menus
            .close_if_container(e.player(), e.container());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.gui_menus.close(e.player());
        Ok(())
    })?;

    Ok(())
}

/// Lists loaded world names cleanly for the GUI selector row.
pub fn list_loaded_worlds() -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(worlds) = World::all() {
        for w in worlds {
            let _ = w.info(|info| {
                // SAFETY: host string valid for callback duration.
                let folder = unsafe {
                    if info.folder.len == 0 || info.folder.ptr.is_null() {
                        ""
                    } else {
                        std::str::from_utf8(std::slice::from_raw_parts(
                            info.folder.ptr,
                            info.folder.len,
                        ))
                        .unwrap_or("")
                    }
                };
                if !folder.is_empty() {
                    names.push(folder.to_owned());
                }
            });
        }
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        names.push("world".to_owned());
    }
    names
}

/// Opens the main ChunkForge 9x6 chest GUI for `player`.
pub fn open_main_menu(state: &Arc<SharedState>, ctx: &Ctx<'_>, player: Uuid) -> Result<()> {
    let worlds = list_loaded_worlds();
    let cur_world = state.selection.read().world.clone();
    let selected_world = if worlds.iter().any(|w| w == &cur_world) {
        cur_world
    } else {
        worlds[0].clone()
    };
    let session = GuiSession {
        view: MenuView::Main,
        selected_world,
        confirm_cancel_at: None,
        confirm_trim_at: None,
        cached_worlds: worlds,
        cached_runs: Vec::new(),
    };
    open_view(state, ctx, player, session)
}

fn open_view(
    state: &Arc<SharedState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    session: GuiSession,
) -> Result<()> {
    let (menu_id, menu) = match session.view {
        MenuView::Main => (MENU_ID_MAIN, build_main_menu(state, &session)?),
        MenuView::TrimUndo => (MENU_ID_TRIM, build_trim_menu(state, &session)?),
    };
    let container_id = ctx.player(player).open(&menu)?;
    state
        .gui_menus
        .open(player, container_id, menu_id, MENU_TYPE, session);
    Ok(())
}

fn render_current_view(
    state: &Arc<SharedState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    session: &GuiSession,
) -> Result<()> {
    open_view(state, ctx, player, session.clone())
}

/// Pure click state machine covering both Main and Trim/Undo menus.
pub fn apply_gui_click(
    state: &Arc<SharedState>,
    session: &mut GuiSession,
    slot: u32,
    is_shift: bool,
    is_right: bool,
) -> GuiAction {
    match session.view {
        MenuView::Main => match slot {
            8 | 51 => GuiAction::SwitchView(MenuView::TrimUndo),
            10 => {
                // Cycle world
                if !session.cached_worlds.is_empty() {
                    let cur = session
                        .cached_worlds
                        .iter()
                        .position(|w| w == &session.selected_world)
                        .unwrap_or(0);
                    let next = (cur + 1) % session.cached_worlds.len();
                    session.selected_world = session.cached_worlds[next].clone();
                    state.selection.write().world = session.selected_world.clone();
                }
                GuiAction::Refresh
            }
            11 => GuiAction::SetWorldBorder(session.selected_world.clone()),
            12..=16 => {
                let idx = (slot - 12) as usize;
                if let Some(w) = session.cached_worlds.get(idx).cloned() {
                    session.selected_world = w.clone();
                    state.selection.write().world = w;
                    GuiAction::Refresh
                } else {
                    GuiAction::None
                }
            }
            19 => {
                let mut sel = state.selection.write();
                sel.shape = sel.shape.prev();
                GuiAction::Refresh
            }
            20 | 21 => {
                let mut sel = state.selection.write();
                sel.shape = sel.shape.next();
                GuiAction::Refresh
            }
            23 => {
                let mut sel = state.selection.write();
                sel.pattern = sel.pattern.prev();
                GuiAction::Refresh
            }
            24 | 25 => {
                let mut sel = state.selection.write();
                sel.pattern = sel.pattern.next();
                GuiAction::Refresh
            }
            28 => set_radius_preset(state, 500.0),
            29 => set_radius_preset(state, 1000.0),
            30 => set_radius_preset(state, 2500.0),
            31 => set_radius_preset(state, 5000.0),
            32 => GuiAction::SetWorldBorder(session.selected_world.clone()),
            34 => GuiAction::SetCenterSpawn(session.selected_world.clone()),
            35 => GuiAction::SetCenterHere(session.selected_world.clone()),
            46 => {
                let mut sel = state.selection.read().clone();
                sel.world = session.selected_world.clone();
                match state.start_task(sel) {
                    Ok(m) => GuiAction::Message(format!("<green>[ChunkForge] {m}")),
                    Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
                }
            }
            47 => match state.pause_task(Some(&session.selected_world)) {
                Ok(m) => GuiAction::Message(format!("<yellow>[ChunkForge] {m}")),
                Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
            },
            48 => match state.continue_task(Some(&session.selected_world)) {
                Ok(m) => GuiAction::Message(format!("<green>[ChunkForge] {m}")),
                Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
            },
            49 => {
                // Two-step confirm cancel button.
                let confirmed = session
                    .confirm_cancel_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
                if confirmed {
                    session.confirm_cancel_at = None;
                    match state.cancel_task_now(Some(&session.selected_world)) {
                        Ok(m) => GuiAction::Message(format!("<red>[ChunkForge] {m}")),
                        Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
                    }
                } else {
                    session.confirm_cancel_at = Some(Instant::now());
                    GuiAction::Message(state.i18n.raw("gui.confirm_cancel"))
                }
            }
            50 => GuiAction::Refresh,
            53 => GuiAction::Close,
            _ => GuiAction::None,
        },
        MenuView::TrimUndo => match slot {
            10 => {
                let confirmed = session
                    .confirm_trim_at
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
                if confirmed {
                    session.confirm_trim_at = None;
                    let mut sel = state.selection.read().clone();
                    sel.world = session.selected_world.clone();
                    let cfg = state.config.read().clone();
                    let req = TrimRequest {
                        selection: sel,
                        max_inhabited_ticks: cfg.trim_default_max_inhabited,
                        inside: false,
                        protect_radius: cfg.trim_protect_radius,
                        spawn_radius: cfg.trim_spawn_radius,
                        backup_before_trim: true,
                    };
                    match spawn_trim_job(Arc::clone(state), req) {
                        Ok(()) => GuiAction::Message(
                            state
                                .i18n
                                .get("gui.trim_started", &[("world", &session.selected_world)]),
                        ),
                        Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
                    }
                } else {
                    session.confirm_trim_at = Some(Instant::now());
                    GuiAction::Message(state.i18n.raw("gui.confirm_trim"))
                }
            }
            11 => {
                session.cached_runs = refresh_undo_runs(state, &session.selected_world)
                    .unwrap_or_default();
                GuiAction::Refresh
            }
            18..=44 => {
                let idx = (slot - 18) as usize;
                let Some(run) = session.cached_runs.get(idx).cloned() else {
                    return GuiAction::None;
                };
                if is_shift && is_right {
                    match delete_undo_run(state, &run.world, &run.run_id) {
                        Ok(()) => {
                            session.cached_runs.retain(|r| r.run_id != run.run_id);
                            GuiAction::Message(
                                state
                                    .i18n
                                    .get("gui.deleted_run", &[("run_id", &run.run_id)]),
                            )
                        }
                        Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
                    }
                } else {
                    match spawn_restore_job(Arc::clone(state), run.world.clone(), run.run_id.clone())
                    {
                        Ok(()) => GuiAction::Message(
                            state
                                .i18n
                                .get("gui.restoring_run", &[("run_id", &run.run_id)]),
                        ),
                        Err(e) => GuiAction::Message(format!("<red>[ChunkForge] {e}")),
                    }
                }
            }
            49 => GuiAction::SwitchView(MenuView::Main),
            53 => GuiAction::Close,
            _ => GuiAction::None,
        },
    }
}

fn set_radius_preset(state: &Arc<SharedState>, radius: f64) -> GuiAction {
    let mut sel = state.selection.write();
    sel.radius_x = radius;
    sel.radius_z = radius;
    GuiAction::Refresh
}

fn build_item(id: &str, name: &str, lore: &[String], glint: bool) -> Result<ItemStack> {
    let mut meta = ItemMeta::new().name(Text::mini(name));
    if !lore.is_empty() {
        meta = meta.lore(lore.iter().map(|s| Text::mini(s)));
    }
    if glint {
        meta = meta.glint(true);
    }
    ItemStack::of(id, 1)?.with(&meta)
}

fn build_main_menu(state: &Arc<SharedState>, session: &GuiSession) -> Result<Menu> {
    let sel = state.selection.read().clone();
    let mspt = *state.server_mspt.read();
    let tps = *state.server_tps.read();
    let tasks = state.tasks.read();
    let task_opt = tasks.get(&session.selected_world).map(|t| t.record.clone());
    let concurrency = tasks.get(&session.selected_world).map(|t| t.concurrency).unwrap_or(0);
    drop(tasks);

    let title = text!(
        "<green><bold>ChunkForge</bold></green> <dark_gray>• <gray>{}",
        session.selected_world
    );
    let mut menu = Menu::chest(6, title);

    // Fill background border.
    for slot in 0u32..54 {
        let pane = build_item("minecraft:gray_stained_glass_pane", " ", &[], false)?;
        menu = menu.set(slot, pane);
    }

    // Slot 4: Overview / Selection compass.
    let total_est = sel.count_chunks(0);
    let info_lore = vec![
        format!("<gray>World: <white>{}", session.selected_world),
        format!("<gray>Shape: <aqua>{}", sel.shape.display_name()),
        format!("<gray>Pattern: <aqua>{}", sel.pattern.display_name()),
        format!("<gray>Center: <white>({:.0}, {:.0})", sel.center_x, sel.center_z),
        format!("<gray>Radius: <white>{:.0} x {:.0}", sel.radius_x, sel.radius_z),
        format!("<gray>Est. Chunks: <white>{total_est}"),
        format!("<gray>Server: <green>{tps:.1} TPS</green> <dark_gray>| <yellow>{mspt:.1} mspt"),
    ];
    menu = menu.set(
        4,
        build_item("minecraft:compass", "<gold><bold>Selection Overview", &info_lore, false)?,
    );

    // Slot 8: Trim & Undo menu shortcut.
    menu = menu.set(
        8,
        build_item(
            "minecraft:shears",
            "<yellow><bold>Trim & Undo Menu",
            &["<gray>Open native Soulshale/Anvil trim panel.".to_owned()],
            false,
        )?,
    );

    // Row 1: World selector.
    menu = menu.set(
        10,
        build_item(
            "minecraft:ender_eye",
            "<aqua>Cycle World",
            &[
                format!("<gray>Active: <white>{}", session.selected_world),
                "<yellow>Click to cycle loaded worlds".to_owned(),
            ],
            false,
        )?,
    );
    menu = menu.set(
        11,
        build_item(
            "minecraft:structure_void",
            "<aqua>Use WorldBorder",
            &["<gray>Match center & radius to world border.".to_owned()],
            false,
        )?,
    );
    for (i, wname) in session.cached_worlds.iter().take(5).enumerate() {
        let selected = *wname == session.selected_world;
        let icon = if wname.contains("nether") {
            "minecraft:netherrack"
        } else if wname.contains("end") {
            "minecraft:end_stone"
        } else {
            "minecraft:grass_block"
        };
        menu = menu.set(
            12 + i as u32,
            build_item(
                icon,
                &format!("<white>{wname}"),
                &[if selected {
                    "<green>Selected".to_owned()
                } else {
                    "<gray>Click to select".to_owned()
                }],
                selected,
            )?,
        );
    }

    // Row 2: Shape & Pattern cyclers.
    menu = menu.set(
        19,
        build_item("minecraft:arrow", "<gray>◀ Prev Shape", &[format!("<gray>Next: <white>{}", sel.shape.prev().display_name())], false)?,
    );
    menu = menu.set(
        20,
        build_item(
            sel.shape.icon_item(),
            &format!("<green><bold>Shape: {}", sel.shape.display_name()),
            &["<gray>Click to cycle forward through all 9 shapes.".to_owned()],
            true,
        )?,
    );
    menu = menu.set(
        21,
        build_item("minecraft:arrow", "<gray>Next Shape ▶", &[format!("<gray>Next: <white>{}", sel.shape.next().display_name())], false)?,
    );

    menu = menu.set(
        23,
        build_item("minecraft:arrow", "<gray>◀ Prev Pattern", &[format!("<gray>Next: <white>{}", sel.pattern.prev().display_name())], false)?,
    );
    menu = menu.set(
        24,
        build_item(
            sel.pattern.icon_item(),
            &format!("<aqua><bold>Pattern: {}", sel.pattern.display_name()),
            &["<gray>Click to cycle forward through all 6 patterns.".to_owned()],
            true,
        )?,
    );
    menu = menu.set(
        25,
        build_item("minecraft:arrow", "<gray>Next Pattern ▶", &[format!("<gray>Next: <white>{}", sel.pattern.next().display_name())], false)?,
    );

    // Row 3: Radius presets & Center buttons.
    for (slot, r) in [(28u32, 500.0), (29, 1000.0), (30, 2500.0), (31, 5000.0)] {
        let active = (sel.radius_x - r).abs() < 0.5 && (sel.radius_z - r).abs() < 0.5;
        menu = menu.set(
            slot,
            build_item(
                if active { "minecraft:emerald" } else { "minecraft:iron_ingot" },
                &format!("<white>Radius {r:.0}"),
                &[format!("<gray>Set radius to <white>{r:.0}</white> blocks.")],
                active,
            )?,
        );
    }
    menu = menu.set(
        32,
        build_item("minecraft:map", "<aqua>Radius: WorldBorder", &["<gray>Use world's border diameter / 2.".to_owned()], false)?,
    );
    menu = menu.set(
        34,
        build_item("minecraft:red_bed", "<gold>Center: Spawn", &["<gray>Set center to world spawn.".to_owned()], false)?,
    );
    menu = menu.set(
        35,
        build_item("minecraft:ender_pearl", "<gold>Center: Here", &["<gray>Set center to your position.".to_owned()], false)?,
    );

    // Row 4: Live 9-segment progress bar.
    let (pct, status_line, stats_lore) = if let Some(ref rec) = task_opt {
        let pct = rec.percent();
        let lore = vec![
            format!("<gray>State: <white>{}", rec.state.as_str()),
            format!("<gray>Chunks: <white>{} / {}", rec.processed, rec.total),
            format!("<gray>Rate: <aqua>{:.1} cps", rec.rate_cps),
            format!("<gray>ETA: <yellow>{}", SharedState::format_eta(rec.eta_secs())),
            format!("<gray>Window: <white>{concurrency} concurrent"),
        ];
        (pct, format!("<green><bold>{pct:.1}% Complete"), lore)
    } else {
        (0.0, "<gray>Idle — No Active Task".to_owned(), vec!["<gray>Press Start to begin pregen.".to_owned()])
    };
    let filled_segments = ((pct / 100.0) * 9.0).round() as u32;
    for i in 0u32..9 {
        let pane_id = if i < filled_segments {
            match task_opt.as_ref().map(|r| r.state) {
                Some(TaskLifecycle::Paused) => "minecraft:yellow_stained_glass_pane",
                Some(TaskLifecycle::Cancelled) => "minecraft:red_stained_glass_pane",
                _ => "minecraft:lime_stained_glass_pane",
            }
        } else {
            "minecraft:black_stained_glass_pane"
        };
        menu = menu.set(36 + i, build_item(pane_id, &status_line, &stats_lore, false)?);
    }

    // Row 5: Action buttons.
    menu = menu.set(46, build_item("minecraft:lime_concrete", "<green><bold>Start", &["<gray>Start pre-generation task.".to_owned()], false)?);
    menu = menu.set(47, build_item("minecraft:yellow_concrete", "<yellow><bold>Pause", &["<gray>Pause running task.".to_owned()], false)?);
    menu = menu.set(48, build_item("minecraft:light_blue_concrete", "<aqua><bold>Continue", &["<gray>Resume paused task.".to_owned()], false)?);

    let confirm_cancel = session
        .confirm_cancel_at
        .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
    menu = menu.set(
        49,
        build_item(
            if confirm_cancel { "minecraft:tnt" } else { "minecraft:red_concrete" },
            if confirm_cancel { "<red><bold>CONFIRM CANCEL!" } else { "<red><bold>Cancel" },
            &[if confirm_cancel {
                "<yellow>Click again to permanently cancel.".to_owned()
            } else {
                "<gray>Requires confirmation click.".to_owned()
            }],
            confirm_cancel,
        )?,
    );
    menu = menu.set(50, build_item("minecraft:clock", "<white>Refresh", &["<gray>Update live progress & stats.".to_owned()], false)?);
    menu = menu.set(51, build_item("minecraft:shears", "<gold>Trim & Undo", &["<gray>Trim unused chunks & manage undo runs.".to_owned()], false)?);
    menu = menu.set(53, build_item("minecraft:barrier", "<red>Close", &["<gray>Close ChunkForge GUI.".to_owned()], false)?);

    Ok(menu)
}

fn build_trim_menu(state: &Arc<SharedState>, session: &GuiSession) -> Result<Menu> {
    let title = text!(
        "<gold><bold>Trim & Undo</bold> <dark_gray>• <gray>{}",
        session.selected_world
    );
    let mut menu = Menu::chest(6, title);
    for slot in 0u32..54 {
        menu = menu.set(slot, build_item("minecraft:gray_stained_glass_pane", " ", &[], false)?);
    }

    let last = state.last_trim.read().clone();
    let info_lore = match last {
        Some(t) => vec![
            format!("<gray>World: <white>{}", session.selected_world),
            format!("<gray>Last Format: <aqua>{}", t.format),
            format!("<gray>Last Removed: <white>{} chunks", t.removed),
            format!("<gray>Freed: <green>{} bytes", t.freed_bytes),
            format!("<gray>Run ID: <white>{}", t.run_id),
        ],
        None => vec![
            format!("<gray>World: <white>{}", session.selected_world),
            "<gray>No trim runs recorded this session.".to_owned(),
        ],
    };
    menu = menu.set(4, build_item("minecraft:book", "<gold><bold>Trim Info", &info_lore, false)?);

    let confirm_trim = session
        .confirm_trim_at
        .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
    menu = menu.set(
        10,
        build_item(
            if confirm_trim { "minecraft:tnt" } else { "minecraft:shears" },
            if confirm_trim { "<red><bold>CONFIRM TRIM!" } else { "<yellow><bold>Start Trim (Outside)" },
            &["<gray>Removes unused chunks outside selection.".to_owned(), "<gray>Creates undo backup automatically.".to_owned()],
            confirm_trim,
        )?,
    );
    menu = menu.set(
        11,
        build_item("minecraft:clock", "<white>Refresh Undo Runs", &["<gray>Reload undo store from disk.".to_owned()], false)?,
    );

    for (i, run) in session.cached_runs.iter().take(27).enumerate() {
        menu = menu.set(
            18 + i as u32,
            build_item(
                "minecraft:chest_minecart",
                &format!("<aqua>Run {}", run.run_id),
                &[
                    format!("<gray>World: <white>{}", run.world),
                    format!("<gray>Size: <white>{} bytes", run.bytes),
                    "<green>Left-click: Restore".to_owned(),
                    "<red>Shift+Right-click: Delete".to_owned(),
                ],
                false,
            )?,
        );
    }

    menu = menu.set(49, build_item("minecraft:arrow", "<yellow>Back to Main Menu", &[], false)?);
    menu = menu.set(53, build_item("minecraft:barrier", "<red>Close", &[], false)?);
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shapes::Shape;

    #[test]
    fn gui_click_handler_cycles_presets_starts_pauses_and_confirms_cancel() {
        let dir = std::env::temp_dir().join(format!("chunkforge_gui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = SharedState::new(dir.clone());
        let mut session = GuiSession {
            view: MenuView::Main,
            selected_world: "world".to_owned(),
            confirm_cancel_at: None,
            confirm_trim_at: None,
            cached_worlds: vec!["world".to_owned(), "world_nether".to_owned()],
            cached_runs: Vec::new(),
        };

        // Cycle shape forward (slot 21) -> Circle.
        assert_eq!(apply_gui_click(&state, &mut session, 21, false, false), GuiAction::Refresh);
        assert_eq!(state.selection.read().shape, Shape::Circle);

        // Radius preset 2500 (slot 30).
        assert_eq!(apply_gui_click(&state, &mut session, 30, false, false), GuiAction::Refresh);
        assert_eq!(state.selection.read().radius_x, 2500.0);

        // Start (slot 46).
        match apply_gui_click(&state, &mut session, 46, false, false) {
            GuiAction::Message(m) => assert!(m.contains("started"), "unexpected msg: {m}"),
            other => panic!("expected Message, got {other:?}"),
        }
        assert!(state.any_running());

        // Pause (slot 47).
        match apply_gui_click(&state, &mut session, 47, false, false) {
            GuiAction::Message(m) => assert!(m.contains("Paused")),
            other => panic!("expected Message, got {other:?}"),
        }
        assert!(!state.any_running());

        // Cancel requires two clicks.
        let first = apply_gui_click(&state, &mut session, 49, false, false);
        assert!(matches!(first, GuiAction::Message(m) if m.contains("confirm")));
        assert!(state.tasks.read().contains_key("world"));

        let second = apply_gui_click(&state, &mut session, 49, false, false);
        assert!(matches!(second, GuiAction::Message(m) if m.contains("Cancelled")));
        assert!(state.tasks.read().is_empty());

        // Switch to Trim & Undo menu (slot 51) and back (slot 49).
        assert_eq!(
            apply_gui_click(&state, &mut session, 51, false, false),
            GuiAction::SwitchView(MenuView::TrimUndo)
        );
        session.view = MenuView::TrimUndo;
        assert_eq!(
            apply_gui_click(&state, &mut session, 49, false, false),
            GuiAction::SwitchView(MenuView::Main)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
