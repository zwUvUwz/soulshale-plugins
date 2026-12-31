//! Interactive 45-slot Glow Selector Chest GUI built on `abi_support::menu::OpenMenuTracker`
//! and Soulshale native `Menu::chest` + `LockedSlots`.

use std::collections::HashMap;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Color, ItemMeta, ItemStack, LockedSlots, Menu, Profile};

use crate::GlowFx;
use crate::color::{GlowColor, GlowMode, SpeedModifier};
use crate::commands::{has_color_perm, has_flashing_perm, has_rainbow_perm};
use crate::config::{GlowConfig, render_text};
use crate::engine::{GlowEngine, SetGlowOutcome, player_world_name};

/// Number of chest rows (5 rows = 45 slots, matching FancyGlow's slots 39/40/41).
pub const MENU_ROWS: u32 = 5;
/// Total top inventory slots in the Glow Selector GUI.
pub const MENU_SIZE: u32 = MENU_ROWS * 9;
/// Vanilla menu type string for a 5-row chest.
pub const MENU_TYPE: &str = "minecraft:generic_9x5";
/// Plugin menu id recorded in [`OpenMenuTracker`].
pub const MENU_ID: &str = "glowfx_selector";

/// Fixed slot layout for all 16 static colors inside the 45-slot chest GUI.
pub const COLOR_SLOTS: [(u32, GlowColor); 16] = [
    (10, GlowColor::Red),
    (11, GlowColor::DarkRed),
    (12, GlowColor::Gold),
    (13, GlowColor::Yellow),
    (14, GlowColor::DarkGreen),
    (15, GlowColor::Green),
    (16, GlowColor::Aqua),
    (19, GlowColor::DarkAqua),
    (20, GlowColor::Blue),
    (21, GlowColor::DarkBlue),
    (22, GlowColor::DarkPurple),
    (23, GlowColor::LightPurple),
    (24, GlowColor::White),
    (25, GlowColor::Gray),
    (30, GlowColor::DarkGray),
    (32, GlowColor::Black),
];

/// Action associated with a clickable slot in the open GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiAction {
    /// Select a static color.
    SelectColor(GlowColor),
    /// Toggle rainbow mode.
    ToggleRainbow,
    /// Toggle flashing mode.
    ToggleFlashing,
    /// Disable active glow (status button).
    DisableGlow,
}

/// Per-player open GUI session state stored inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct GlowMenuSession {
    /// Clickable slot -> action mapping for the currently displayed menu.
    pub actions: HashMap<u32, GuiAction>,
}

/// Builds the slot -> [`GuiAction`] table for a given [`GlowConfig`].
#[must_use]
pub fn build_action_map(cfg: &GlowConfig) -> HashMap<u32, GuiAction> {
    let mut actions = HashMap::with_capacity(20);
    for &(slot, color) in &COLOR_SLOTS {
        actions.insert(slot, GuiAction::SelectColor(color));
    }
    let rainbow_slot = cfg.inventory.rainbow.slot.min(MENU_SIZE - 1);
    let flashing_slot = cfg.inventory.flashing.slot.min(MENU_SIZE - 1);
    let status_slot = cfg.inventory.status.slot.min(MENU_SIZE - 1);
    actions.insert(rainbow_slot, GuiAction::ToggleRainbow);
    actions.insert(flashing_slot, GuiAction::ToggleFlashing);
    actions.insert(status_slot, GuiAction::DisableGlow);
    actions
}

/// Opens the interactive Glow Selector Chest GUI for `player`.
pub fn open_glow_gui(
    engine: &Arc<GlowEngine>,
    tracker: &OpenMenuTracker<GlowMenuSession>,
    ctx: &Ctx<'_>,
    player: Uuid,
) -> Result<()> {
    let cfg = engine.config();
    let active_mode = engine.get_mode(player);
    let actions = build_action_map(&cfg);
    let mut menu = Menu::chest(MENU_ROWS, render_text(&cfg.inventory.title));

    let items = build_gui_stacks(&cfg, player, active_mode);
    for (slot, stack) in items {
        menu = menu.set(slot, stack);
    }

    let container_id = ctx.player(player).open(&menu)?;
    tracker.open(
        player,
        container_id,
        MENU_ID,
        MENU_TYPE,
        GlowMenuSession { actions },
    );
    Ok(())
}

/// Refreshes all items in an already-open Glow Selector GUI for `player`.
pub fn refresh_glow_gui(
    engine: &Arc<GlowEngine>,
    tracker: &OpenMenuTracker<GlowMenuSession>,
    ctx: &Ctx<'_>,
    player: Uuid,
) {
    if !tracker.is_open(player) {
        return;
    }
    let cfg = engine.config();
    let active_mode = engine.get_mode(player);
    let items = build_gui_stacks(&cfg, player, active_mode);
    for (slot, stack) in items {
        let _ = ctx.player(player).set_menu_slot(slot, &stack);
    }
}

/// Registers inventory click, drag, and close listeners for the Glow Selector GUI.
pub fn register_gui_events(load: &mut Load<GlowFx, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.gui_tracker.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.gui_tracker.get_cloned(player) else {
            return Ok(());
        };
        LockedSlots::top(MENU_SIZE).guard_click(e);

        if e.slot() < 0 {
            return Ok(());
        }
        let slot = e.slot() as u32;
        if slot >= MENU_SIZE {
            return Ok(());
        }
        let Some(&action) = session.data.actions.get(&slot) else {
            return Ok(());
        };
        handle_gui_action(plugin, ctx, player, action);
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if plugin.gui_tracker.matches_menu_type(player, e.menu_type()) {
            LockedSlots::top(MENU_SIZE).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            plugin
                .gui_tracker
                .close_if_container(e.player(), e.container());
            Ok(())
        })?;

    Ok(())
}

fn handle_gui_action(plugin: &GlowFx, ctx: &Ctx<'_>, player: Uuid, action: GuiAction) {
    let cfg = plugin.engine.config();
    let p = Player::new(player);
    let perm_check = |node: &str| p.has_permission(node).unwrap_or(false);
    let player_name = p.name().unwrap_or_default();
    let world_name = player_world_name(player);

    match action {
        GuiAction::SelectColor(color) => {
            if !has_color_perm(perm_check, color) {
                let _ = p.send(render_text(&cfg.messages.no_permission));
                play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                return;
            }
            let current = plugin.engine.get_mode(player);
            let target = if current.is_flashing() && !current.is_rainbow() {
                GlowMode::Flashing(color)
            } else {
                GlowMode::Static(color)
            };
            match plugin.engine.set_player_glow(
                Some(ctx),
                player,
                &player_name,
                &world_name,
                target,
                SpeedModifier::Normal,
                false,
            ) {
                SetGlowOutcome::Updated(_) => {
                    let _ = p.send(render_text(&cfg.messages.enable_glow));
                    play_ui_sound(player, "minecraft:block.note_block.pling", 0.7, 1.3);
                    refresh_glow_gui_deferred(&plugin.engine, &plugin.gui_tracker, player);
                }
                SetGlowOutcome::AlreadySelected => {
                    let _ = p.send(render_text(&cfg.messages.color_already_selected));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                SetGlowOutcome::WorldDisabled => {
                    let _ = p.send(render_text(&cfg.messages.disabled_world_message));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                _ => {}
            }
        }
        GuiAction::ToggleRainbow => {
            if !has_rainbow_perm(perm_check) {
                let _ = p.send(render_text(&cfg.messages.no_permission));
                play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                return;
            }
            let outcome = plugin.engine.toggle_rainbow_in_memory(
                player,
                &player_name,
                &world_name,
                SpeedModifier::Normal,
            );
            match outcome {
                SetGlowOutcome::Updated(mode) => {
                    plugin.engine.sync_player_visual(Some(ctx), player);
                    let msg = if mode.is_rainbow() {
                        &cfg.messages.enable_rainbow
                    } else {
                        &cfg.messages.disable_rainbow
                    };
                    let _ = p.send(render_text(msg));
                    play_ui_sound(player, "minecraft:block.note_block.pling", 0.7, 1.5);
                    refresh_glow_gui_deferred(&plugin.engine, &plugin.gui_tracker, player);
                }
                SetGlowOutcome::Disabled => {
                    plugin.engine.sync_player_visual(Some(ctx), player);
                    let _ = p.send(render_text(&cfg.messages.disable_rainbow));
                    play_ui_sound(player, "minecraft:block.note_block.bass", 0.7, 0.9);
                    refresh_glow_gui_deferred(&plugin.engine, &plugin.gui_tracker, player);
                }
                SetGlowOutcome::WorldDisabled => {
                    let _ = p.send(render_text(&cfg.messages.disabled_world_message));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                _ => {}
            }
        }
        GuiAction::ToggleFlashing => {
            if !has_flashing_perm(perm_check) {
                let _ = p.send(render_text(&cfg.messages.no_permission));
                play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                return;
            }
            let outcome = plugin.engine.toggle_flashing_in_memory(
                player,
                &player_name,
                &world_name,
                SpeedModifier::Normal,
            );
            match outcome {
                SetGlowOutcome::Updated(mode) => {
                    plugin.engine.sync_player_visual(Some(ctx), player);
                    let msg = if mode.is_flashing() {
                        &cfg.messages.enable_flashing
                    } else {
                        &cfg.messages.disable_flashing
                    };
                    let _ = p.send(render_text(msg));
                    play_ui_sound(player, "minecraft:block.note_block.pling", 0.7, 1.2);
                    refresh_glow_gui_deferred(&plugin.engine, &plugin.gui_tracker, player);
                }
                SetGlowOutcome::FlashRainbowDisallowed => {
                    let _ = p.send(render_text(&cfg.messages.flashing_with_rainbow));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                SetGlowOutcome::WorldDisabled => {
                    let _ = p.send(render_text(&cfg.messages.disabled_world_message));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                _ => {}
            }
        }
        GuiAction::DisableGlow => {
            match plugin.engine.set_player_glow(
                Some(ctx),
                player,
                &player_name,
                &world_name,
                GlowMode::None,
                SpeedModifier::Normal,
                true,
            ) {
                SetGlowOutcome::Disabled => {
                    let _ = p.send(render_text(&cfg.messages.disable_glow));
                    play_ui_sound(player, "minecraft:block.note_block.bass", 0.7, 0.8);
                    refresh_glow_gui_deferred(&plugin.engine, &plugin.gui_tracker, player);
                }
                SetGlowOutcome::NotGlowing => {
                    let _ = p.send(render_text(&cfg.messages.not_glowing));
                    play_ui_sound(player, "minecraft:entity.villager.no", 0.7, 1.0);
                }
                _ => {}
            }
        }
    }
}

fn refresh_glow_gui_deferred(
    engine: &Arc<GlowEngine>,
    tracker: &Arc<OpenMenuTracker<GlowMenuSession>>,
    player: Uuid,
) {
    let eng = Arc::clone(engine);
    let trk = Arc::clone(tracker);
    abi_support::menu::defer_on_player(player, move |pctx| {
        refresh_glow_gui(&eng, &trk, pctx, player);
        Ok(())
    });
}

fn build_gui_stacks(cfg: &GlowConfig, player: Uuid, active_mode: GlowMode) -> Vec<(u32, ItemStack)> {
    let p = Player::new(player);
    let perm_check = |node: &str| p.has_permission(node).unwrap_or(false);
    let mut out = Vec::with_capacity(MENU_SIZE as usize);

    // 1. Optional filler panes across all 45 slots.
    if cfg.inventory.filler.enabled {
        let filler_mat = normalize_material_id(&cfg.inventory.filler.material);
        for slot in 0..MENU_SIZE {
            if let Some(stack) = build_simple_item(
                &filler_mat,
                &cfg.inventory.filler.name,
                &[],
                None,
                None,
                false,
            ) {
                out.push((slot, stack));
            }
        }
    }

    // 2. All 16 static colors.
    for &(slot, color) in &COLOR_SLOTS {
        let unlocked = has_color_perm(perm_check, color);
        let selected = active_mode.static_color() == Some(color);
        let name = cfg.inventory.items.name_for(color);
        let mut lore = Vec::new();
        if unlocked {
            lore.push(cfg.inventory.items.color_lore.clone());
            if selected {
                lore.push("<green>✔ Currently Selected</green>".to_owned());
            }
        } else {
            lore.push(format!(
                "<red>✖ Locked</red> <gray>(requires {})</gray>",
                color.permission_node()
            ));
        }

        let item = if unlocked {
            build_simple_item(
                "minecraft:leather_helmet",
                name,
                &lore,
                Some(Color::rgb(color.rgb_hex_u32())),
                None,
                selected,
            )
        } else {
            build_simple_item(
                "minecraft:red_stained_glass_pane",
                name,
                &lore,
                None,
                None,
                false,
            )
        };
        if let Some(stack) = item {
            replace_slot(&mut out, slot, stack);
        }
    }

    // 3. Rainbow button.
    let rainbow_slot = cfg.inventory.rainbow.slot.min(MENU_SIZE - 1);
    let rainbow_unlocked = has_rainbow_perm(perm_check);
    let rainbow_selected = active_mode.is_rainbow();
    let mut rainbow_lore = cfg.inventory.rainbow.lore.clone();
    if !rainbow_unlocked {
        rainbow_lore.push("<red>✖ Locked</red> <gray>(requires fancyglow.rainbow)</gray>".to_owned());
    } else if rainbow_selected {
        rainbow_lore.push("<green>✔ Active — Click to toggle</green>".to_owned());
    }
    let rainbow_profile = (rainbow_unlocked && !cfg.inventory.rainbow.texture.is_empty())
        .then(|| Profile::textures(&cfg.inventory.rainbow.texture));
    let rainbow_mat = if !rainbow_unlocked {
        "minecraft:barrier"
    } else if rainbow_profile.is_some() {
        "minecraft:player_head"
    } else {
        "minecraft:nether_star"
    };
    if let Some(stack) = build_simple_item(
        rainbow_mat,
        &cfg.inventory.rainbow.name,
        &rainbow_lore,
        None,
        rainbow_profile.as_ref(),
        rainbow_selected,
    ) {
        replace_slot(&mut out, rainbow_slot, stack);
    }

    // 4. Flashing button.
    let flashing_slot = cfg.inventory.flashing.slot.min(MENU_SIZE - 1);
    let flashing_unlocked = has_flashing_perm(perm_check);
    let flashing_selected = active_mode.is_flashing();
    let mut flashing_lore = cfg.inventory.flashing.lore.clone();
    if !flashing_unlocked {
        flashing_lore
            .push("<red>✖ Locked</red> <gray>(requires fancyglow.flashing)</gray>".to_owned());
    } else if flashing_selected {
        flashing_lore.push("<green>✔ Active — Click to toggle</green>".to_owned());
    }
    let flashing_profile = (flashing_unlocked && !cfg.inventory.flashing.texture.is_empty())
        .then(|| Profile::textures(&cfg.inventory.flashing.texture));
    let flashing_mat = if !flashing_unlocked {
        "minecraft:barrier"
    } else if flashing_profile.is_some() {
        "minecraft:player_head"
    } else {
        "minecraft:glowstone_dust"
    };
    if let Some(stack) = build_simple_item(
        flashing_mat,
        &cfg.inventory.flashing.name,
        &flashing_lore,
        None,
        flashing_profile.as_ref(),
        flashing_selected,
    ) {
        replace_slot(&mut out, flashing_slot, stack);
    }

    // 5. Status / Disable button.
    let status_slot = cfg.inventory.status.slot.min(MENU_SIZE - 1);
    let mode_label = format_mode_for_gui(cfg, active_mode);
    let status_lore: Vec<String> = if active_mode.is_active() {
        cfg.inventory
            .status
            .lore_selected
            .iter()
            .map(|line| line.replace("%mode%", &mode_label))
            .collect()
    } else {
        cfg.inventory.status.lore_click.clone()
    };
    let status_mat = if active_mode.is_active() {
        "minecraft:beacon"
    } else {
        "minecraft:glass"
    };
    if let Some(stack) = build_simple_item(
        status_mat,
        &cfg.inventory.status.name,
        &status_lore,
        None,
        None,
        active_mode.is_active(),
    ) {
        replace_slot(&mut out, status_slot, stack);
    }

    out
}

fn replace_slot(out: &mut Vec<(u32, ItemStack)>, slot: u32, stack: ItemStack) {
    if let Some(existing) = out.iter_mut().find(|(s, _)| *s == slot) {
        existing.1 = stack;
    } else {
        out.push((slot, stack));
    }
}

fn build_simple_item(
    material_id: &str,
    name: &str,
    lore: &[String],
    dye: Option<Color>,
    profile: Option<&Profile>,
    glint: bool,
) -> Option<ItemStack> {
    let stack = ItemStack::of(material_id, 1)
        .or_else(|_| ItemStack::of("minecraft:stone", 1))
        .ok()?;
    let mut meta = ItemMeta::new()
        .name(render_text(name))
        .hide("minecraft:attribute_modifiers")
        .hide("minecraft:dyed_color")
        .hide("minecraft:enchantments");
    if !lore.is_empty() {
        meta = meta.lore(lore.iter().map(|l| render_text(l)).collect::<Vec<_>>());
    }
    if let Some(c) = dye {
        meta = meta.color(c);
    }
    if let Some(prof) = profile {
        meta = meta.profile(prof);
    }
    for (comp, snbt) in meta.components() {
        let _ = stack.set_component(&comp, &snbt);
    }
    if glint {
        let _ = stack.set_component("minecraft:enchantment_glint_override", "true");
    }
    Some(stack)
}

fn format_mode_for_gui(cfg: &GlowConfig, mode: GlowMode) -> String {
    match mode {
        GlowMode::None => cfg.messages.glow_status_none.clone(),
        GlowMode::Static(c) => cfg.color_display_mini(c).to_owned(),
        GlowMode::Rainbow => "<rainbow>Rainbow</rainbow>".to_owned(),
        GlowMode::Flashing(c) => format!("Flashing {}", cfg.color_display_mini(c)),
        GlowMode::FlashingRainbow => "<rainbow>Flashing Rainbow</rainbow>".to_owned(),
    }
}

/// Normalizes a Bukkit-style material constant (e.g. `GRAY_STAINED_GLASS_PANE`) into a
/// `minecraft:<id>` resource location.
#[must_use]
pub fn normalize_material_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return "minecraft:gray_stained_glass_pane".to_owned();
    }
    if trimmed.contains(':') {
        trimmed
    } else {
        format!("minecraft:{trimmed}")
    }
}

fn play_ui_sound(player: Uuid, sound_id: &str, volume: f32, pitch: f32) {
    let pos = Player::new(player)
        .position()
        .map(|p| p.pos)
        .unwrap_or(Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        });
    let _ = Player::new(player).sound(sound_id, sound_source::MASTER, pos, volume, pitch);
}
