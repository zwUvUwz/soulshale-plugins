//! Interactive Stats Allocation & Reset Confirmation Chest GUIs built from `gui.yml`
//! using `abi_support::menu::OpenMenuTracker`.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, LockedSlots, Menu, Player, Uuid, event};

use crate::config::StatDef;
use crate::engine::{AllocateResult, StatsEngine};
use crate::text::{
    clear_player_modifiers, format_text, schedule_apply_player_attributes, to_text,
};

/// View type currently open for a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// 54-slot main stat allocation grid.
    Main,
    /// 27-slot reset confirmation dialog.
    ResetConfirm,
}

/// Action bound to a slot in the open GUI.
#[derive(Clone, Debug)]
pub enum SlotAction {
    /// No-op filler/profile card.
    None,
    /// Allocate points to the specified uppercase stat ID.
    AllocateStat(String),
    /// Open reset confirmation dialog.
    OpenResetConfirm,
    /// Execute stat reset and return to main GUI.
    ConfirmReset,
    /// Return to main GUI from confirm dialog.
    CancelReset,
    /// Close the inventory menu.
    Close,
}

/// Per-player session stored in [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct StatsMenuSession {
    /// Active view kind.
    pub kind: MenuKind,
    /// Menu size (`rows * 9`).
    pub size: u32,
    /// Slot index -> action.
    pub actions: HashMap<u32, SlotAction>,
}

/// Shared runtime state wrapping [`StatsEngine`] and [`OpenMenuTracker`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Core stat engine.
    pub engine: Arc<StatsEngine>,
    /// Active open menu tracker.
    pub menus: OpenMenuTracker<StatsMenuSession>,
}

fn material_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.starts_with("head-") || lower == "player_head" {
        "minecraft:player_head".to_owned()
    } else if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

fn build_item(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let stack = ItemStack::of(&material_id(material), 1)
        .or_else(|_| ItemStack::of("minecraft:paper", 1))
        .ok()?;
    let mut meta = ItemMeta::new().name(to_text(name));
    if !lore.is_empty() {
        let lines: Vec<Text> = lore.iter().map(|l| to_text(l)).collect();
        meta = meta.lore(lines);
    }
    let _ = stack.apply(&meta);
    Some(stack)
}

fn format_number(val: f64) -> String {
    if (val - val.round()).abs() < 0.005 {
        format!("{:.0}", val.round())
    } else if (val * 10.0 - (val * 10.0).round()).abs() < 0.05 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
    }
}

fn render_stat_bonus(def: &StatDef, value: f64) -> String {
    def.bonus_format.replace("{value}", &format_number(value))
}

fn play_ui_sound(player_uuid: Uuid, sound: &str, enabled: bool) {
    if !enabled || sound.trim().is_empty() {
        return;
    }
    let player = Player::new(player_uuid);
    let pos = player.position().map(|p| p.pos).unwrap_or(Vec3 { x: 0.0, y: 0.0, z: 0.0 });
    let _ = player.sound(sound, sound_source::MASTER, pos, 0.8, 1.2);
}

/// Opens the 54-slot main Stats Allocation GUI for `player_uuid`.
pub fn open_main_gui(ctx: &Ctx<'_>, state: &RuntimeState, player_uuid: Uuid) -> Result<()> {
    open_stats_gui(ctx, state, player_uuid, player_uuid, false)
}

/// Opens a read-only 54-slot view of `target_uuid`'s stats for `viewer_uuid`.
pub fn open_view_gui(
    ctx: &Ctx<'_>,
    state: &RuntimeState,
    viewer_uuid: Uuid,
    target_uuid: Uuid,
) -> Result<()> {
    open_stats_gui(ctx, state, viewer_uuid, target_uuid, true)
}

fn open_stats_gui(
    ctx: &Ctx<'_>,
    state: &RuntimeState,
    viewer_uuid: Uuid,
    target_uuid: Uuid,
    read_only: bool,
) -> Result<()> {
    let bundle = state.engine.bundle();
    let gui = &bundle.gui;
    let player_name = Player::new(target_uuid)
        .name()
        .unwrap_or_else(|_| {
            state
                .engine
                .get_or_create_player(target_uuid, None)
                .player_name
        });
    let rec = state.engine.get_or_create_player(target_uuid, Some(&player_name));
    let skills = state.engine.read_skill_levels(target_uuid);
    let power_level = state.engine.power_level(target_uuid);
    let used_points = rec.used_points();
    let currency = if bundle.main.economy.currency_name.trim().is_empty() {
        bundle.message("economy.default-currency", "Xu").to_owned()
    } else {
        bundle.main.economy.currency_name.clone()
    };

    let title = if read_only {
        bundle
            .message(
                "gui.main.title-view",
                "<dark_gray>[<#54a0ff><bold>Hồ Sơ: {player_name}</bold></#54a0ff><dark_gray>] <gray>(Chế độ xem)",
            )
            .replace("{player_name}", &player_name)
    } else {
        gui.main_title.clone()
    };
    let mut menu = Menu::chest(gui.main_rows, to_text(&title));
    let mut actions = HashMap::new();

    for deco in &gui.main_decorations {
        for &slot in &deco.slots {
            if let Some(item) = build_item(&deco.material, &deco.name, &[]) {
                menu = menu.set(slot, item);
                actions.insert(slot, SlotAction::None);
            }
        }
    }

    // Profile head
    let profile_name = gui.player_profile.name.replace("{player_name}", &player_name);
    let profile_lore: Vec<String> = gui
        .player_profile
        .lore
        .iter()
        .map(|l| {
            l.replace("{player_name}", &player_name)
                .replace("{available_points}", &rec.available_points.to_string())
                .replace("{used_points}", &used_points.to_string())
                .replace("{total_points}", &rec.total_earned_points.to_string())
                .replace("{mcmmo_power_level}", &power_level.to_string())
        })
        .collect();
    for &slot in &gui.player_profile.slots {
        if let Some(item) = build_item(&gui.player_profile.material, &profile_name, &profile_lore) {
            menu = menu.set(slot, item);
            actions.insert(slot, SlotAction::None);
        }
    }

    // 12 RPG stat cards
    for def in &bundle.stats {
        if !def.enabled {
            continue;
        }
        let bd = state
            .engine
            .stat_breakdown(target_uuid, &def.id, &skills)
            .unwrap_or(crate::engine::StatBreakdown {
                stat_id: def.id.clone(),
                allocated_points: 0,
                max_cap: def.max_points_cap,
                allocated_bonus: 0.0,
                auto_bonus: 0.0,
                total_bonus: 0.0,
            });
        let name = gui.stat_card_name.replace("{stat_name}", &def.name);
        let mut lore = Vec::new();
        for line in &gui.stat_card_lore {
            if read_only && (line.contains("Chuột") || line.contains("[+]") || line.contains("[++]") || line.contains("[+++]")) {
                continue;
            }
            if line.contains("{description}") {
                for dl in &def.description {
                    lore.push(dl.clone());
                }
            } else {
                lore.push(
                    line.replace("{points}", &bd.allocated_points.to_string())
                        .replace("{max_cap}", &bd.max_cap.to_string())
                        .replace(
                            "{allocated_bonus}",
                            &render_stat_bonus(def, bd.allocated_bonus),
                        )
                        .replace("{auto_bonus}", &render_stat_bonus(def, bd.auto_bonus))
                        .replace("{total_bonus}", &render_stat_bonus(def, bd.total_bonus)),
                );
            }
        }
        if let Some(item) = build_item(&def.icon, &name, &lore) {
            menu = menu.set(def.slot, item);
            actions.insert(
                def.slot,
                if read_only {
                    SlotAction::None
                } else {
                    SlotAction::AllocateStat(def.id.clone())
                },
            );
        }
    }

    // Reset button (or read-only indicator in view mode)
    if read_only {
        let view_name = bundle.message(
            "gui.main.view-only-card.name",
            "<gradient:#f1c40f:#e67e22><bold>CHẾ ĐỘ XEM HỒ SƠ</bold></gradient>",
        );
        let view_lore = vec![
            format!("<white>Bạn đang xem thông tin của: <yellow>{player_name}"),
            "<gray>Hồ sơ này chỉ hỗ trợ xem trực quan.".to_owned(),
        ];
        for &slot in &gui.reset_button.slots {
            if let Some(item) = build_item("SPYGLASS", view_name, &view_lore) {
                menu = menu.set(slot, item);
                actions.insert(slot, SlotAction::None);
            }
        }
    } else {
        let reset_lore: Vec<String> = gui
            .reset_button
            .lore
            .iter()
            .map(|l| {
                l.replace("{used_points}", &used_points.to_string())
                    .replace("{reset_cost}", &format_number(bundle.main.economy.reset_cost))
                    .replace("{currency}", &currency)
            })
            .collect();
        for &slot in &gui.reset_button.slots {
            if let Some(item) =
                build_item(&gui.reset_button.material, &gui.reset_button.name, &reset_lore)
            {
                menu = menu.set(slot, item);
                actions.insert(slot, SlotAction::OpenResetConfirm);
            }
        }
    }

    // Close button
    for &slot in &gui.close_button.slots {
        if let Some(item) = build_item(
            &gui.close_button.material,
            &gui.close_button.name,
            &gui.close_button.lore,
        ) {
            menu = menu.set(slot, item);
            actions.insert(slot, SlotAction::Close);
        }
    }

    let container_id = ctx.player(viewer_uuid).open(&menu)?;
    state.menus.open(
        viewer_uuid,
        container_id,
        if read_only {
            "mcmmostats_view"
        } else {
            "mcmmostats_main"
        },
        format!("minecraft:generic_9x{}", gui.main_rows),
        StatsMenuSession {
            kind: MenuKind::Main,
            size: gui.main_rows * 9,
            actions,
        },
    );
    Ok(())
}

/// Opens the 27-slot Reset Confirmation dialog for `player_uuid`.
pub fn open_reset_confirm_gui(
    ctx: &Ctx<'_>,
    state: &RuntimeState,
    player_uuid: Uuid,
) -> Result<()> {
    let bundle = state.engine.bundle();
    let gui = &bundle.gui;
    let player_name = Player::new(player_uuid)
        .name()
        .unwrap_or_else(|_| "Player".to_owned());
    let rec = state.engine.get_or_create_player(player_uuid, Some(&player_name));
    let used_points = rec.used_points();
    let currency = if bundle.main.economy.currency_name.trim().is_empty() {
        "Xu".to_owned()
    } else {
        bundle.main.economy.currency_name.clone()
    };

    let mut menu = Menu::chest(gui.confirm_rows, to_text(&gui.confirm_title));
    let mut actions = HashMap::new();

    for deco in &gui.confirm_decorations {
        for &slot in &deco.slots {
            if let Some(item) = build_item(&deco.material, &deco.name, &[]) {
                menu = menu.set(slot, item);
                actions.insert(slot, SlotAction::None);
            }
        }
    }

    let confirm_lore: Vec<String> = gui
        .confirm_button
        .lore
        .iter()
        .map(|l| {
            l.replace("{used_points}", &used_points.to_string())
                .replace("{reset_cost}", &format_number(bundle.main.economy.reset_cost))
                .replace("{currency}", &currency)
        })
        .collect();
    for &slot in &gui.confirm_button.slots {
        if let Some(item) = build_item(
            &gui.confirm_button.material,
            &gui.confirm_button.name,
            &confirm_lore,
        ) {
            menu = menu.set(slot, item);
            actions.insert(slot, SlotAction::ConfirmReset);
        }
    }

    let info_lore: Vec<String> = gui
        .info_card
        .lore
        .iter()
        .map(|l| {
            l.replace("{player_name}", &player_name)
                .replace("{player_balance}", "N/A")
                .replace("{reset_cost}", &format_number(bundle.main.economy.reset_cost))
                .replace("{currency}", &currency)
        })
        .collect();
    for &slot in &gui.info_card.slots {
        if let Some(item) = build_item(&gui.info_card.material, &gui.info_card.name, &info_lore) {
            menu = menu.set(slot, item);
            actions.insert(slot, SlotAction::None);
        }
    }

    for &slot in &gui.cancel_button.slots {
        if let Some(item) = build_item(
            &gui.cancel_button.material,
            &gui.cancel_button.name,
            &gui.cancel_button.lore,
        ) {
            menu = menu.set(slot, item);
            actions.insert(slot, SlotAction::CancelReset);
        }
    }

    let container_id = ctx.player(player_uuid).open(&menu)?;
    state.menus.open(
        player_uuid,
        container_id,
        "mcmmostats_reset_confirm",
        format!("minecraft:generic_9x{}", gui.confirm_rows),
        StatsMenuSession {
            kind: MenuKind::ResetConfirm,
            size: gui.confirm_rows * 9,
            actions,
        },
    );
    Ok(())
}

/// Registers inventory click/close and player join/quit lifecycle listeners.
pub fn register_events(
    load: &mut Load<crate::McMmoStats, Concurrent>,
) -> Result<()> {
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, ev| {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player_uuid = ev.player();
        if let Some(session) = plugin.state.menus.get_cloned(player_uuid)
            && session.menu_type == ev.menu_type()
        {
            LockedSlots::top(session.data.size).guard_drag(ev);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClick>().handle(|plugin, _ctx, ev| {
        if ev.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player_uuid = ev.player();
        let session = plugin.state.menus.get_cloned(player_uuid);
        let Some(session) = session else {
            return Ok(());
        };
        if !plugin
            .state
            .menus
            .matches_menu_type(player_uuid, ev.menu_type())
        {
            return Ok(());
        }

        // Cancel all clicks inside our plugin GUI.
        LockedSlots::top(session.data.size).guard_click(ev);
        if ev.slot() < 0 || (ev.slot() as u32) >= session.data.size {
            return Ok(());
        }
        let slot = ev.slot() as u32;
        let Some(action) = session.data.actions.get(&slot).cloned() else {
            return Ok(());
        };

        let bundle = plugin.state.engine.bundle();
        let sounds_on = bundle.main.sounds_enabled;

        match action {
            SlotAction::None => {}
            SlotAction::Close => {
                abi_support::menu::defer_close_menu(player_uuid);
                plugin.state.menus.close(player_uuid);
                play_ui_sound(player_uuid, "ui.button.click", sounds_on);
            }
            SlotAction::OpenResetConfirm => {
                let st = std::sync::Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player_uuid, move |pctx| {
                    let _ = open_reset_confirm_gui(pctx, &st, player_uuid);
                    Ok(())
                });
                play_ui_sound(player_uuid, "ui.button.click", sounds_on);
            }
            SlotAction::CancelReset => {
                let st = std::sync::Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player_uuid, move |pctx| {
                    let _ = open_main_gui(pctx, &st, player_uuid);
                    Ok(())
                });
                play_ui_sound(player_uuid, "ui.button.click", sounds_on);
            }
            SlotAction::ConfirmReset => {
                if !Player::new(player_uuid)
                    .has_permission(crate::commands::PERM_RESET)
                    .unwrap_or(false)
                    && !Player::new(player_uuid)
                        .has_permission(crate::commands::PERM_ADMIN)
                        .unwrap_or(false)
                {
                    let _ = Player::new(player_uuid).send(to_text("<red>Bạn không có quyền tẩy điểm."));
                    play_ui_sound(player_uuid, "entity.villager.no", sounds_on);
                    return Ok(());
                }
                if let Err(msg) = crate::commands::charge_reset_cost(&plugin.state.engine, player_uuid) {
                    let _ = Player::new(player_uuid).send(to_text(&msg));
                    play_ui_sound(player_uuid, "entity.villager.no", sounds_on);
                    return Ok(());
                }
                let player_name = Player::new(player_uuid).name().ok();
                match plugin
                    .state
                    .engine
                    .reset_stats(player_uuid, player_name.as_deref())
                {
                    Ok(refunded) => {
                        schedule_apply_player_attributes(
                            std::sync::Arc::clone(&plugin.state.engine),
                            player_uuid,
                        );
                        let _ = Player::new(player_uuid).send(Text::legacy(&format_text(
                            &format!("<green>Đã tẩy toàn bộ chỉ số và hoàn lại <yellow>{refunded}</yellow> điểm tiềm năng!"),
                        )));
                        play_ui_sound(player_uuid, "ui.toast.challenge_complete", sounds_on);
                    }
                    Err(err) => {
                        let _ = Player::new(player_uuid).send(Text::legacy(&format!(
                            "§cLỗi khi tẩy điểm: {err}"
                        )));
                        play_ui_sound(player_uuid, "block.anvil.land", sounds_on);
                    }
                }
                let st = std::sync::Arc::clone(&plugin.state);
                abi_support::menu::defer_on_player(player_uuid, move |pctx| {
                    let _ = open_main_gui(pctx, &st, player_uuid);
                    Ok(())
                });
            }
            SlotAction::AllocateStat(stat_id) => {
                let amount = if ev.click() == click::QUICK_MOVE {
                    10
                } else if ev.button() == 1 {
                    50
                } else {
                    1
                };
                let player_name = Player::new(player_uuid).name().ok();
                match plugin
                    .state
                    .engine
                    .allocate(player_uuid, player_name.as_deref(), &stat_id, amount)
                {
                    Ok(AllocateResult::Ok {
                        stat_id,
                        allocated,
                        new_stat_points,
                        available_remaining,
                    }) => {
                        schedule_apply_player_attributes(
                            std::sync::Arc::clone(&plugin.state.engine),
                            player_uuid,
                        );
                        let sound = if allocated > 1 {
                            "entity.experience_orb.pickup"
                        } else {
                            "ui.button.click"
                        };
                        play_ui_sound(player_uuid, sound, sounds_on);
                        let _ = Player::new(player_uuid).send(Text::legacy(&format_text(&format!(
                            "<green>+{allocated} <aqua>{stat_id}</aqua> <gray>(Tổng: <yellow>{new_stat_points}</yellow>, Còn lại: <gold>{available_remaining}</gold>)"
                        ))));
                        let st = std::sync::Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player_uuid, move |pctx| {
                            let _ = open_main_gui(pctx, &st, player_uuid);
                            Ok(())
                        });
                    }
                    Ok(AllocateResult::NotEnoughPoints) => {
                        play_ui_sound(player_uuid, "entity.villager.no", sounds_on);
                        let _ = Player::new(player_uuid).send(to_text(
                            "<red>Bạn không còn điểm tiềm năng khả dụng!",
                        ));
                    }
                    Ok(AllocateResult::CapReached { stat_id, cap }) => {
                        play_ui_sound(player_uuid, "entity.villager.no", sounds_on);
                        let _ = Player::new(player_uuid).send(to_text(&format!(
                            "<red>Chỉ số <yellow>{stat_id}</yellow> đã đạt giới hạn tối đa ({cap})!"
                        )));
                    }
                    Ok(AllocateResult::UnknownStat | AllocateResult::InvalidAmount) => {
                        play_ui_sound(player_uuid, "block.anvil.land", sounds_on);
                    }
                    Err(err) => {
                        play_ui_sound(player_uuid, "block.anvil.land", sounds_on);
                        let _ = Player::new(player_uuid).send(Text::legacy(&format!(
                            "§cLỗi cộng điểm: {err}"
                        )));
                    }
                }
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, ev| {
        let _ = plugin
            .state
            .menus
            .close_if_container(ev.player(), ev.container());
        Ok(())
    })?;

    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
        let player_uuid = ev.player();
        let name = Some(ev.name().to_owned());
        let _ = plugin
            .state
            .engine
            .get_or_create_player(player_uuid, name.as_deref());
        let bundle = plugin.state.engine.bundle();
        if bundle.main.formula.auto_sync_existing_levels
            && let Ok(claimed) = plugin
                .state
                .engine
                .claim_milestones(player_uuid, name.as_deref())
        {
            for m in claimed {
                let msg = bundle
                    .hybrid
                    .milestone_message
                    .replace("<level>", &m.level.to_string())
                    .replace("<skill>", &m.skill)
                    .replace("<points>", &m.points.to_string());
                let _ = Player::new(player_uuid).send(to_text(&msg));
            }
        }
        schedule_apply_player_attributes(std::sync::Arc::clone(&plugin.state.engine), player_uuid);
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
        clear_player_modifiers(ev.player());
        let _ = plugin.state.menus.close(ev.player());
        plugin.state.engine.unload_player(ev.player());
        Ok(())
    })?;

    Ok(())
}
