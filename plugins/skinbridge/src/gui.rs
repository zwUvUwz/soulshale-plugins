//! Paginated 54-slot `/skins` Chest GUI built on `soulshale.inventories` and
//! `abi_support::OpenMenuTracker` (zero `WrongOwner`, matches SkinsRestorer `/skins`).

use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;

use crate::SkinBridge;
use crate::engine::SkinEngine;
use crate::model::{SkinData, SkinType, format_abi_uuid};

const MENU_TYPE: &str = "minecraft:generic_9x6";
const MENU_ID: &str = "skinbridge_skins_gui";
const PAGE_SLOTS: usize = 45;

/// One skin entry displayed in a slot of the `/skins` GUI.
#[derive(Clone, Debug)]
pub struct GuiSkinEntry {
    /// Skin display name / identifier passed to `assign_skin`.
    pub display_name: String,
    /// Skin type label (`custom`, `recommended`, `player`, `url`, `legacy`).
    pub skin_type: SkinType,
    /// Optional arm variant.
    pub variant: Option<crate::model::SkinVariant>,
}

/// Per-player open `/skins` GUI session state.
#[derive(Clone, Debug)]
pub struct SkinsGuiSession {
    /// Zero-based page index.
    pub page: usize,
    /// Optional display filter (empty = all available skins).
    pub filter: String,
    /// Entries rendered into slots `0..45` for deterministic click mapping.
    pub slot_entries: Vec<GuiSkinEntry>,
}

/// Registers inventory click/drag/close handlers for the `/skins` Chest GUI.
pub fn register_events(load: &mut Load<SkinBridge, soulshale_plugin::Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.gui_menus.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        LockedSlots::top(54).guard_click(e);
        if e.slot() < 0 || e.slot() >= 54 {
            return Ok(());
        }
        let slot = e.slot() as usize;
        let Some(mut session) = plugin.gui_menus.get_cloned(player).map(|s| s.data) else {
            return Ok(());
        };
        let cfg = plugin.engine.config();
        let prefix = cfg.prefix();

        match slot {
            0..45 => {
                if let Some(entry) = session.slot_entries.get(slot).cloned() {
                    let p = Player::new(player);
                    if cfg.is_skin_disabled(&entry.display_name)
                        && !p.has_permission("skinbridge.bypassdisabled").unwrap_or(false)
                    {
                        let _ = p.send(Text::mini(&format!(
                            "{prefix}<red>The skin '{}' is disabled.",
                            entry.display_name
                        )));
                        return Ok(());
                    }
                    let bypass_cd = p.has_permission("skinbridge.bypasscooldown").unwrap_or(false);
                    if !bypass_cd && cfg.skin_change_cooldown_secs > 0 {
                        let rem = plugin.engine.check_cooldown(player, "skin");
                        if rem > 0 {
                            let _ = p.send(Text::mini(&format!(
                                "{prefix}<red>Please wait <gold>{rem}s</gold> before changing your skin again."
                            )));
                            return Ok(());
                        }
                    }
                    let pname = p.name().unwrap_or_else(|_| format_abi_uuid(player));
                    if !bypass_cd {
                        plugin
                            .engine
                            .apply_cooldown(player, "skin", cfg.skin_change_cooldown_secs);
                    }
                    match plugin.engine.assign_skin(
                        player,
                        pname,
                        entry.display_name,
                        entry.variant,
                        false,
                        Some(player),
                    ) {
                        Ok(msg) => {
                            let _ = p.send(Text::mini(&format!("{prefix}<green>{msg}")));
                        }
                        Err(err) => {
                            let _ = p.send(Text::mini(&format!("{prefix}<red>{err}")));
                        }
                    }
                    plugin.gui_menus.close(player);
                    abi_support::menu::defer_close_menu(player);
                }
            }
            45 => {
                if session.page > 0 {
                    session.page -= 1;
                    reopen_deferred(&plugin.engine, &plugin.gui_menus, player, session);
                }
            }
            48 => {
                let p = Player::new(player);
                if let Some(chosen) = plugin.engine.pick_random_skin() {
                    let pname = p.name().unwrap_or_else(|_| format_abi_uuid(player));
                    match plugin.engine.assign_skin(
                        player,
                        pname,
                        chosen.display_name,
                        chosen.variant,
                        false,
                        Some(player),
                    ) {
                        Ok(msg) => {
                            let _ = p.send(Text::mini(&format!("{prefix}<green>{msg}")));
                        }
                        Err(err) => {
                            let _ = p.send(Text::mini(&format!("{prefix}<red>{err}")));
                        }
                    }
                } else {
                    let _ = p.send(Text::mini(&format!(
                        "{prefix}<yellow>No recommended or cached skins available."
                    )));
                }
                plugin.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
            }
            49 => {
                plugin.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
            }
            50 => {
                let p = Player::new(player);
                match plugin.engine.clear_skin(player) {
                    Ok(_) => {
                        let _ = p.send(Text::mini(&format!(
                            "{prefix}<green>Your skin has been cleared."
                        )));
                    }
                    Err(err) => {
                        let _ = p.send(Text::mini(&format!(
                            "{prefix}<red>Failed to clear skin: {err}"
                        )));
                    }
                }
                plugin.gui_menus.close(player);
                abi_support::menu::defer_close_menu(player);
            }
            53 => {
                session.page = session.page.saturating_add(1);
                reopen_deferred(&plugin.engine, &plugin.gui_menus, player, session);
            }
            _ => {}
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        if plugin
            .gui_menus
            .matches_menu_type(e.player(), e.menu_type())
        {
            LockedSlots::top(54).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            plugin
                .gui_menus
                .close_if_container(e.player(), e.container());
            Ok(())
        })?;

    Ok(())
}

/// Schedules opening the `/skins` Chest GUI safely on the player's owner thread.
pub fn open_for_player(
    engine: &Arc<SkinEngine>,
    gui_menus: &Arc<OpenMenuTracker<SkinsGuiSession>>,
    player: Uuid,
    page: usize,
    filter: String,
) {
    let eng = Arc::clone(engine);
    let menus = Arc::clone(gui_menus);
    let session = SkinsGuiSession {
        page,
        filter,
        slot_entries: Vec::new(),
    };
    let _ = scheduler::run_on(Owner::of_entity(player), 0, move |ctx| {
        open_session(&eng, &menus, ctx, player, session)
    });
}

fn reopen_deferred(
    engine: &Arc<SkinEngine>,
    gui_menus: &Arc<OpenMenuTracker<SkinsGuiSession>>,
    player: Uuid,
    session: SkinsGuiSession,
) {
    let eng = Arc::clone(engine);
    let menus = Arc::clone(gui_menus);
    abi_support::menu::defer_on_player(player, move |ctx| {
        let _ = open_session(&eng, &menus, ctx, player, session);
        Ok(())
    });
}

fn open_session(
    engine: &SkinEngine,
    gui_menus: &OpenMenuTracker<SkinsGuiSession>,
    ctx: &Ctx<'_>,
    player: Uuid,
    mut session: SkinsGuiSession,
) -> Result<()> {
    let all_skins: Vec<SkinData> = engine.search_skins(&session.filter, 500);
    let total_pages = all_skins.len().saturating_sub(1) / PAGE_SLOTS + 1;
    if session.page >= total_pages {
        session.page = total_pages.saturating_sub(1);
    }
    let start = session.page * PAGE_SLOTS;
    let slice = all_skins.get(start..).unwrap_or(&[]);

    session.slot_entries.clear();
    let title = format!(
        "<gold><bold>Skins</bold></gold> <dark_gray>• <gray>Page {}/{}",
        session.page + 1,
        total_pages
    );
    let mut menu = Menu::chest(6, Text::mini(&title));

    for (idx, skin) in slice.iter().take(PAGE_SLOTS).enumerate() {
        let variant_label = skin
            .variant
            .map(|v| v.as_str())
            .unwrap_or("classic");
        let item = make_item(
            "minecraft:player_head",
            &format!("<gold>{}", skin.display_name),
            &[
                format!("<gray>Type: <white>{}", skin.skin_type.as_str()),
                format!("<gray>Model: <white>{variant_label}"),
                String::new(),
                "<green>Click to apply this skin!".to_owned(),
            ],
            false,
        )?;
        menu = menu.set(idx as u32, item);
        session.slot_entries.push(GuiSkinEntry {
            display_name: skin.display_name.clone(),
            skin_type: skin.skin_type,
            variant: skin.variant,
        });
    }

    if session.page > 0 {
        menu = menu.set(45, make_item("minecraft:arrow", "<yellow>Previous Page", &[], false)?);
    }
    menu = menu
        .set(
            48,
            make_item(
                "minecraft:ender_eye",
                "<aqua><bold>Random Skin",
                &["<gray>Pick a random recommended skin".to_owned()],
                true,
            )?,
        )
        .set(49, make_item("minecraft:barrier", "<red>Close", &[], false)?)
        .set(
            50,
            make_item(
                "minecraft:milk_bucket",
                "<yellow>Clear Skin",
                &["<gray>Reset your skin to default".to_owned()],
                false,
            )?,
        );
    if session.page + 1 < total_pages {
        menu = menu.set(53, make_item("minecraft:arrow", "<yellow>Next Page", &[], false)?);
    }

    let container_id = ctx.player(player).open(&menu)?;
    gui_menus.open(player, container_id, MENU_ID, MENU_TYPE, session);
    Ok(())
}

fn make_item(
    material: &str,
    name_mini: &str,
    lore_mini: &[String],
    glint: bool,
) -> Result<ItemStack> {
    let mut meta = ItemMeta::new().name(Text::mini(name_mini)).glint(glint);
    if !lore_mini.is_empty() {
        let lines: Vec<Text> = lore_mini.iter().map(|s| Text::mini(s)).collect();
        meta = meta.lore(lines);
    }
    ItemStack::of(material, 1)?.with(&meta)
}
