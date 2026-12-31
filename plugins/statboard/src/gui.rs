//! Interactive Chest GUI for StatBoard backed by `abi_support::menu::OpenMenuTracker`.

use abi_support::menu::OpenMenuTracker;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::event::{ClickEvent, MenuEvent};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ItemMeta, ItemStack, Menu, Owner, Player};

use crate::StatBoard;
use crate::format::{format_count, format_distance, format_duration, prettify_key, top_entries};
use crate::model::PlayerStatisticsSnapshot;

const MENU_TYPE: &str = "minecraft:generic_9x3";
const MENU_ROWS: u32 = 3;
const MENU_ID: &str = "statboard_overview";

/// Session state tracked while a player views the StatBoard Chest GUI.
#[derive(Clone, Debug)]
pub struct GuiSession {
    /// Target player UUID being inspected.
    pub target_uuid: uuid::Uuid,
    /// Target player name being inspected.
    pub target_name: String,
    /// Currently selected detail category (`None` = overview).
    pub detail_key: Option<&'static str>,
}

/// Manages active StatBoard GUI sessions.
#[derive(Debug, Default)]
pub struct StatGui {
    tracker: OpenMenuTracker<GuiSession>,
}

impl StatGui {
    /// Creates an empty GUI tracker.
    pub fn new() -> Self {
        Self {
            tracker: OpenMenuTracker::new(),
        }
    }

    /// Opens the interactive 27-slot StatBoard Chest GUI for `viewer`.
    pub fn open_for(
        &self,
        ctx: &Ctx<'_>,
        viewer_raw: Uuid,
        snap: &PlayerStatisticsSnapshot,
        detail_key: Option<&'static str>,
    ) -> Result<()> {
        let title = match detail_key {
            Some(k) => Text::legacy(&format!("&6Stats: &e{} &8({})", snap.name, prettify_key(k))),
            None => Text::legacy(&format!("&6PlayerStats » &e{}", snap.name)),
        };

        let menu = build_menu(snap, title);
        let container_id = ctx.player(viewer_raw).open(&menu)?;
        self.tracker.open(
            viewer_raw,
            container_id,
            MENU_ID,
            MENU_TYPE,
            GuiSession {
                target_uuid: snap.uuid,
                target_name: snap.name.clone(),
                detail_key,
            },
        );
        Ok(())
    }

    /// Clears all tracked GUI sessions (called on disable).
    pub fn clear(&self) {
        self.tracker.clear();
    }

    /// Clears a single player's tracked GUI session (called on disconnect).
    pub fn close(&self, player: Uuid) {
        self.tracker.close(player);
    }

    /// Cancels inventory drags inside the StatBoard GUI.
    pub fn handle_drag(&self, ev: &mut soulshale_plugin::event::DragEvent<'_>) {
        if (ev.flags() & menu_flag::PLUGIN) == 0 {
            return;
        }
        if self.tracker.matches_menu_type(ev.player(), ev.menu_type()) {
            soulshale_plugin::LockedSlots::top(MENU_ROWS * 9).guard_drag(ev);
        }
    }

    /// Handles inventory click events inside the StatBoard GUI.
    pub fn handle_click(&self, plugin: &StatBoard, _ctx: &Ctx<'_>, ev: &mut ClickEvent<'_>) {
        if (ev.flags() & menu_flag::PLUGIN) == 0 {
            return;
        }
        let viewer = ev.player();
        if !self.tracker.matches_menu_type(viewer, ev.menu_type()) {
            return;
        }
        ev.cancel();

        let slot = ev.slot();
        if slot < 0 {
            return;
        }
        let Some(session) = self.tracker.get_cloned(viewer) else {
            return;
        };

        let detail_key = match slot {
            10 => Some("movement"),
            11 => Some("blocks_broken"),
            12 => Some("blocks_placed"),
            13 => Some("playtime"),
            14 => Some("combat"),
            15 => Some("interactions"),
            16 => Some("crafting"),
            20 => Some("drops"),
            21 => Some("pickups"),
            22 => Some("totals"),
            26 => {
                abi_support::menu::defer_close_menu(viewer);
                self.tracker.close(viewer);
                return;
            }
            _ => return,
        };

        if let Some(key) = detail_key
            && let Some(snap) = plugin.stats().snapshot(session.data.target_uuid)
        {
            let detail_limit = plugin.runtime().settings.display.detail_limit;
            let msg = crate::format::format_detail(&snap, key, detail_limit);
            let _ = Player::new(viewer).send(Text::legacy(&msg));
        }
    }

    /// Cleans up session state when the player closes the menu.
    pub fn handle_close(&self, ev: &MenuEvent<'_>) {
        let _ = self.tracker.close_if_container(ev.player(), ev.container());
    }
}

fn build_menu(snap: &PlayerStatisticsSnapshot, title: Text) -> Menu {
    let mut menu = Menu::chest(MENU_ROWS, title);
    for slot in 0..(MENU_ROWS * 9) {
        if let Some(filler) = make_item("minecraft:gray_stained_glass_pane", " ", &[] as &[&str]) {
            menu = menu.set(slot, filler);
        }
    }

    if let Some(m) = make_item(
        "minecraft:leather_boots",
        "&eMovement",
        &[
            format!("&7Walk: &f{}", format_distance(snap.walk_distance)),
            format!("&7Sprint: &f{}", format_distance(snap.sprint_distance)),
            format!("&7Sneak: &f{}", format_distance(snap.sneak_distance)),
            format!("&7Jumps: &f{}", format_count(snap.jump_count)),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(10, m);
    }
    if let Some(m) = make_item(
        "minecraft:iron_pickaxe",
        "&cBlocks Broken",
        &[
            format!("&7Total: &f{}", format_count(snap.blocks_broken)),
            top_line(&snap.broken_blocks),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(11, m);
    }
    if let Some(m) = make_item(
        "minecraft:grass_block",
        "&aBlocks Placed",
        &[
            format!("&7Total: &f{}", format_count(snap.blocks_placed)),
            top_line(&snap.placed_blocks),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(12, m);
    }
    if let Some(m) = make_item(
        "minecraft:clock",
        "&bPlaytime",
        &[
            format!("&7Total: &f{}", format_duration(snap.play_time_secs())),
            format!("&7Joins: &f{}", format_count(snap.join_count)),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(13, m);
    }
    if let Some(m) = make_item(
        "minecraft:iron_sword",
        "&4Combat",
        &[
            format!("&7Entity Kills: &f{}", format_count(snap.total_entity_kills())),
            format!("&7Deaths: &f{}", format_count(snap.death_count)),
            top_line(&snap.entity_kills),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(14, m);
    }
    if let Some(m) = make_item(
        "minecraft:oak_button",
        "&dInteractions",
        &[
            format!("&7Total: &f{}", format_count(snap.total_interactions())),
            top_line(&snap.interactions),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(15, m);
    }
    if let Some(m) = make_item(
        "minecraft:crafting_table",
        "&6Crafting",
        &[
            format!("&7Total: &f{}", format_count(snap.total_crafted())),
            top_line(&snap.crafted_items),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(16, m);
    }
    if let Some(m) = make_item(
        "minecraft:dropper",
        "&7Drops",
        &[
            format!("&7Total: &f{}", format_count(snap.total_dropped())),
            top_line(&snap.dropped_items),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(20, m);
    }
    if let Some(m) = make_item(
        "minecraft:hopper",
        "&ePickups",
        &[
            format!("&7Total: &f{}", format_count(snap.total_picked_up())),
            top_line(&snap.picked_up_items),
            "&8Click for chat details".to_owned(),
        ],
    ) {
        menu = menu.set(21, m);
    }
    if let Some(m) = make_item(
        "minecraft:book",
        "&fTotals Summary",
        &[
            format!("&7Distance: &f{}", format_distance(snap.total_distance())),
            format!(
                "&7Blocks: &f{}",
                format_count(snap.blocks_broken + snap.blocks_placed)
            ),
            format!("&7Playtime: &f{}", format_duration(snap.play_time_secs())),
            "&8Click for full totals".to_owned(),
        ],
    ) {
        menu = menu.set(22, m);
    }
    if let Some(m) = make_item("minecraft:barrier", "&cClose", &["&7Click to close".to_owned()]) {
        menu = menu.set(26, m);
    }

    menu
}

fn make_item(id: &str, name: &str, lore_lines: &[impl AsRef<str>]) -> Option<ItemStack> {
    let stack = ItemStack::of(id, 1).ok()?;
    let mut meta = ItemMeta::new().name(Text::legacy(name));
    if !lore_lines.is_empty() {
        let lore: Vec<Text> = lore_lines
            .iter()
            .map(|l| Text::legacy(l.as_ref()))
            .collect();
        meta = meta.lore(lore);
    }
    let _ = stack.apply(&meta);
    Some(stack)
}

fn top_line(map: &std::collections::HashMap<String, i64>) -> String {
    if let Some((k, v)) = top_entries(map, 1).into_iter().next() {
        format!("&7Top: &f{} &8({})", prettify_key(&k), format_count(v))
    } else {
        "&7Top: &8None".to_owned()
    }
}

/// Ensures menu helper stays accessible when `Owner` is imported.
#[allow(dead_code)]
fn _owner_marker(_: Owner) {}
