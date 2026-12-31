//! Interactive status/settings Chest GUI for `/treefeller config` using `OpenMenuTracker`.

use std::sync::Arc;

use abi_support::i18n::I18n;
use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Uuid, event};

use crate::{PERM_ADMIN, PERM_CONFIG, PERM_RELOAD, PERM_TOGGLE, TreeFeller, TreeFellerState};

const MENU_ROWS: u32 = 3;
const MENU_SIZE: u32 = MENU_ROWS * 9;
const MENU_TYPE: &str = "minecraft:generic_9x3";

const SLOT_TOGGLE: u32 = 10;
const SLOT_REPLANT: u32 = 11;
const SLOT_PREVENT_BREAK: u32 = 12;
const SLOT_LEAVE_STUMP: u32 = 13;
const SLOT_PLAYER_LEAVES: u32 = 14;
const SLOT_STATS: u32 = 15;
const SLOT_RELOAD: u32 = 16;

/// Session data stored inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct ConfigMenuSession {
    /// Menu slot count (`27`).
    pub size: u32,
}

/// Opens the TreeFeller status/settings Chest GUI for `viewer`.
pub fn open_config_gui(
    state: &TreeFellerState,
    i18n: &I18n,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    menus: &OpenMenuTracker<ConfigMenuSession>,
) -> Result<()> {
    let cfg = state.config();
    let enabled = state.is_enabled_for(viewer, cfg.default_enabled);

    let mut menu = Menu::chest(MENU_ROWS, Text::legacy(&i18n.raw("gui.title")));

    // Fill border with gray stained glass panes.
    if let Some(pane) = build_item("minecraft:gray_stained_glass_pane", " ", &[]) {
        for slot in 0..MENU_SIZE {
            if let Ok(copy) = pane.try_clone() {
                menu = menu.set(slot, copy);
            }
        }
    }

    let on_str = i18n.raw("gui.value_on");
    let off_str = i18n.raw("gui.value_off");
    let admin_lore = i18n.raw("gui.admin_toggle_lore");

    // Slot 10: Player toggle
    let toggle_mat = if enabled {
        "minecraft:lime_dye"
    } else {
        "minecraft:gray_dye"
    };
    let toggle_state = if enabled {
        i18n.raw("gui.toggle.status_enabled")
    } else {
        i18n.raw("gui.toggle.status_disabled")
    };
    if let Some(item) = build_item(
        toggle_mat,
        &i18n.raw("gui.toggle.name"),
        &[
            i18n.get("gui.toggle.status", &[("state", &toggle_state)]),
            i18n.raw("gui.toggle.lore"),
        ],
    ) {
        menu = menu.set(SLOT_TOGGLE, item);
    }

    // Slot 11: Sapling replant (live runtime toggle for admins)
    let replant_mat = if cfg.replant_saplings {
        "minecraft:oak_sapling"
    } else {
        "minecraft:dead_bush"
    };
    let replant_val = if cfg.replant_saplings {
        &on_str
    } else {
        &off_str
    };
    if let Some(item) = build_item(
        replant_mat,
        &i18n.raw("gui.replant.name"),
        &[
            i18n.get("gui.value_line", &[("value", replant_val)]),
            admin_lore.clone(),
        ],
    ) {
        menu = menu.set(SLOT_REPLANT, item);
    }

    // Slot 12: Prevent breakage
    let pb_mat = if cfg.prevent_breakage {
        "minecraft:shield"
    } else {
        "minecraft:wooden_axe"
    };
    let pb_val = if cfg.prevent_breakage {
        &on_str
    } else {
        &off_str
    };
    if let Some(item) = build_item(
        pb_mat,
        &i18n.raw("gui.prevent_break.name"),
        &[
            i18n.get("gui.value_line", &[("value", pb_val)]),
            admin_lore.clone(),
        ],
    ) {
        menu = menu.set(SLOT_PREVENT_BREAK, item);
    }

    // Slot 13: Leave stump
    let stump_mat = if cfg.leave_stump {
        "minecraft:oak_log"
    } else {
        "minecraft:iron_axe"
    };
    let stump_val = if cfg.leave_stump { &on_str } else { &off_str };
    if let Some(item) = build_item(
        stump_mat,
        &i18n.raw("gui.leave_stump.name"),
        &[
            i18n.get("gui.value_line", &[("value", stump_val)]),
            admin_lore.clone(),
        ],
    ) {
        menu = menu.set(SLOT_LEAVE_STUMP, item);
    }

    // Slot 14: Player leaves
    let leaf_mat = if cfg.player_leaves {
        "minecraft:oak_leaves"
    } else {
        "minecraft:shears"
    };
    let leaf_val = if cfg.player_leaves {
        &on_str
    } else {
        &off_str
    };
    if let Some(item) = build_item(
        leaf_mat,
        &i18n.raw("gui.player_leaves.name"),
        &[
            i18n.get("gui.value_line", &[("value", leaf_val)]),
            admin_lore,
        ],
    ) {
        menu = menu.set(SLOT_PLAYER_LEAVES, item);
    }

    // Slot 15: Status summary
    let tools_s = cfg.tools.len().to_string();
    let trees_s = cfg.trees.len().to_string();
    let min_logs_s = cfg.required_logs.to_string();
    let max_logs_s = cfg.max_logs.to_string();
    let scan_s = cfg.scan_distance.to_string();
    let min_leaves_s = cfg.required_leaves.to_string();
    let detect_s = cfg.leaf_detect_range.to_string();
    let break_range_s = cfg.leaf_break_range.to_string();
    let with_sneak_s = cfg.with_sneak.to_string();
    let without_sneak_s = cfg.without_sneak.to_string();
    let cooldown_s = cfg.cooldown_ticks.to_string();
    let felled_s = state.trees_felled().to_string();
    if let Some(item) = build_item(
        "minecraft:book",
        &i18n.raw("gui.stats.name"),
        &[
            i18n.get("gui.stats.tools", &[("tools", &tools_s)]),
            i18n.get("gui.stats.trees", &[("trees", &trees_s)]),
            i18n.get(
                "gui.stats.logs",
                &[
                    ("min_logs", &min_logs_s),
                    ("max_logs", &max_logs_s),
                    ("scan", &scan_s),
                ],
            ),
            i18n.get(
                "gui.stats.leaves",
                &[
                    ("min_leaves", &min_leaves_s),
                    ("detect", &detect_s),
                    ("break_range", &break_range_s),
                ],
            ),
            i18n.get(
                "gui.stats.sneak",
                &[
                    ("with_sneak", &with_sneak_s),
                    ("without_sneak", &without_sneak_s),
                ],
            ),
            i18n.get("gui.stats.cooldown", &[("ticks", &cooldown_s)]),
            i18n.get("gui.stats.behavior", &[("behavior", cfg.log_behavior.as_str())]),
            i18n.get("gui.stats.felled", &[("felled", &felled_s)]),
        ],
    ) {
        menu = menu.set(SLOT_STATS, item);
    }

    // Slot 16: Reload config
    if let Some(item) = build_item(
        "minecraft:emerald",
        &i18n.raw("gui.reload.name"),
        &[i18n.raw("gui.reload.lore")],
    ) {
        menu = menu.set(SLOT_RELOAD, item);
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    menus.open(
        viewer,
        container_id,
        "treefeller_config",
        MENU_TYPE,
        ConfigMenuSession { size: MENU_SIZE },
    );
    Ok(())
}

fn build_item(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let stack = ItemStack::of(material, 1)
        .or_else(|_| ItemStack::of("minecraft:stone", 1))
        .ok()?;
    let mut meta = ItemMeta::new().name(Text::legacy(name));
    if !lore.is_empty() {
        meta = meta.lore(lore.iter().map(|l| Text::legacy(l)));
    }
    let _ = stack.apply(&meta);
    Some(stack)
}

fn has_admin(viewer: Uuid) -> bool {
    let p = Player::new(viewer);
    p.has_permission(PERM_ADMIN).unwrap_or(false)
        || p.has_permission(PERM_CONFIG).unwrap_or(false)
}

/// Registers inventory click/drag/close handlers for the TreeFeller settings GUI.
pub fn register_menu_events(load: &mut Load<TreeFeller, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if !plugin.menus.matches_menu_type(viewer, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.menus.get_cloned(viewer) else {
            return Ok(());
        };
        LockedSlots::top(session.data.size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let p = Player::new(viewer);

        let defer_refresh = || {
            let st = Arc::clone(&plugin.state);
            let i18n = Arc::clone(&plugin.i18n);
            let menus = Arc::clone(&plugin.menus);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_config_gui(&st, &i18n, pctx, viewer, &menus);
                Ok(())
            });
        };

        match slot {
            SLOT_TOGGLE => {
                if !p.has_permission(PERM_TOGGLE).unwrap_or(false)
                    && !p.has_permission(PERM_ADMIN).unwrap_or(false)
                {
                    let _ = p.send(Text::legacy(&plugin.i18n.raw("errors.no_perm")));
                    return Ok(());
                }
                let def = plugin.state.config().default_enabled;
                let now_on = plugin.state.toggle_player(viewer, def);
                let key = if now_on {
                    "cmd.toggle.on"
                } else {
                    "cmd.toggle.off"
                };
                let _ = p.send(Text::legacy(&plugin.i18n.raw(key)));
                defer_refresh();
            }
            SLOT_REPLANT => {
                if has_admin(viewer) {
                    plugin.state.update_config(|c| {
                        c.replant_saplings = !c.replant_saplings;
                    });
                    defer_refresh();
                }
            }
            SLOT_PREVENT_BREAK => {
                if has_admin(viewer) {
                    plugin.state.update_config(|c| {
                        c.prevent_breakage = !c.prevent_breakage;
                    });
                    defer_refresh();
                }
            }
            SLOT_LEAVE_STUMP => {
                if has_admin(viewer) {
                    plugin.state.update_config(|c| {
                        c.leave_stump = !c.leave_stump;
                    });
                    defer_refresh();
                }
            }
            SLOT_PLAYER_LEAVES => {
                if has_admin(viewer) {
                    plugin.state.update_config(|c| {
                        c.player_leaves = !c.player_leaves;
                    });
                    defer_refresh();
                }
            }
            SLOT_RELOAD if has_admin(viewer) || p.has_permission(PERM_RELOAD).unwrap_or(false) => {
                let warnings = plugin.state.reload();
                let locale = plugin.state.config().locale.clone();
                plugin.i18n.set_locale(&locale);
                plugin.i18n.reload();
                for w in warnings {
                    soulshale_plugin::warn!("treefeller: {w}");
                }
                let _ = p.send(Text::legacy(&plugin.i18n.raw("cmd.reload.ok")));
                defer_refresh();
            }
            _ => {}
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if let Some(session) = plugin.menus.get_cloned(viewer)
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.size).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        let _ = plugin
            .menus
            .close_if_container(e.player(), e.container());
        Ok(())
    })?;

    Ok(())
}
