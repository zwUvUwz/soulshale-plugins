//! Live Soulshale runtime for `dropeditor`:
//! - Event listeners for `ENTITY_SPAWN`, `ENTITY_DROPS`, `BLOCK_PLACE`, `BLOCK_DROP`
//! - Interactive Chest GUI (`OpenMenuTracker`) for viewing and editing mob & block drop tables
//! - Spawner tracking + placed-block anti-exploit tracking + safe item creation

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::events::{menu_flag, spawn_reason};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Menu, Player, Uuid, World, event, raw};

use crate::config::LoadedBundle;
use crate::drops::{
    DropRegistry, DropTable, PlacedBlockTracker, RollContext, TargetKind, TrackedPos,
    normalize_id, roll_table, short_id,
};
use crate::text::to_text;

/// Permission node to open/use the drop editor GUI.
pub const PERM_EDIT: &str = "dropeditor.edit";
/// Permission node for admin commands.
pub const PERM_ADMIN: &str = "dropeditor.admin";
/// Permission node to reload configuration and drop tables.
pub const PERM_RELOAD: &str = "dropeditor.reload";

/// Minecraft menu type for the 3-row menus (main, options).
pub const MENU_TYPE_9X3: &str = "minecraft:generic_9x3";
/// Minecraft menu type for the 6-row menus (mob list, drop items editor).
pub const MENU_TYPE_9X6: &str = "minecraft:generic_9x6";

/// Common editable mobs shown in the quick mob picker GUI.
pub const COMMON_MOBS: &[&str] = &[
    "minecraft:zombie",
    "minecraft:skeleton",
    "minecraft:creeper",
    "minecraft:spider",
    "minecraft:enderman",
    "minecraft:blaze",
    "minecraft:ghast",
    "minecraft:witch",
    "minecraft:slime",
    "minecraft:magma_cube",
    "minecraft:wither_skeleton",
    "minecraft:piglin",
    "minecraft:drowned",
    "minecraft:phantom",
    "minecraft:pillager",
    "minecraft:vindicator",
    "minecraft:evoker",
    "minecraft:guardian",
    "minecraft:shulker",
    "minecraft:ender_dragon",
    "minecraft:wither",
    "minecraft:warden",
    "minecraft:cow",
    "minecraft:pig",
    "minecraft:sheep",
    "minecraft:chicken",
    "minecraft:iron_golem",
    "minecraft:villager",
];

/// Active GUI view for a player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorView {
    /// Root selector (Edit mob drops / Edit block drops).
    Main,
    /// Mob selection list.
    MobSelect,
    /// Options screen for a specific mob or block target.
    TargetOptions { id: String, kind: TargetKind },
    /// Drop items editor (slots 0..=44 editable items, bottom row = controls).
    DropItems { id: String, kind: TargetKind },
}

/// Session state stored inside [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub struct EditorSession {
    /// Current GUI view.
    pub view: EditorView,
}

/// Shared concurrent runtime state owned by [`crate::DropEditor`].
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/dropeditor`).
    pub data_dir: PathBuf,
    /// Hot-reloadable config & language bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Configured mob and block drop tables.
    pub registry: DropRegistry,
    /// Anti-exploit player-placed block tracker.
    pub tracker: PlacedBlockTracker,
    /// UUIDs of mobs known to have spawned from a monster spawner.
    pub spawner_mobs: RwLock<HashSet<abi_support::PlayerKey>>,
    /// Serializes disk saves (`drops.json`, `meta_data.json`, `blockTracker.json.gz`).
    save_lock: parking_lot::Mutex<()>,
    /// Active open Chest GUI sessions.
    pub sessions: OpenMenuTracker<EditorSession>,
}

impl RuntimeState {
    /// Creates runtime state loading configs & JSON data from `../DropEdit2/` (if present).
    #[must_use]
    pub fn new(data_dir: PathBuf) -> Self {
        let cfg_dir = LoadedBundle::resolve_config_dir(&data_dir);
        let bundle = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let registry = DropRegistry::new();
        let tracker = PlacedBlockTracker::new();

        let data_path = bundle.data_dir();
        if let Err(e) = registry.load_from_dir(&data_path) {
            soulshale_plugin::warn!("dropeditor failed to load drops.json: {e}");
        }
        if let Err(e) = tracker.load_gzip(&data_path.join("blockTracker.json.gz")) {
            soulshale_plugin::warn!("dropeditor failed to load blockTracker.json.gz: {e}");
        }

        Self {
            data_dir,
            bundle: RwLock::new(bundle),
            registry,
            tracker,
            spawner_mobs: RwLock::new(HashSet::new()),
            save_lock: parking_lot::Mutex::new(()),
            sessions: OpenMenuTracker::new(),
        }
    }

    /// Cheap snapshot of the current config/language bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads YAML configs and JSON data from disk.
    pub fn reload(&self) -> Arc<LoadedBundle> {
        let cfg_dir = LoadedBundle::resolve_config_dir(&self.data_dir);
        let fresh = Arc::new(LoadedBundle::load_from_dir(&cfg_dir));
        let data_path = fresh.data_dir();
        if let Err(e) = self.registry.load_from_dir(&data_path) {
            soulshale_plugin::warn!("dropeditor reload drops.json failed: {e}");
        }
        if let Err(e) = self.tracker.load_gzip(&data_path.join("blockTracker.json.gz")) {
            soulshale_plugin::warn!("dropeditor reload blockTracker.json.gz failed: {e}");
        }
        *self.bundle.write() = Arc::clone(&fresh);
        fresh
    }

    /// Saves drop tables and metadata (without rewriting full gzip block tracker).
    pub fn save_tables(&self) {
        let _io = self.save_lock.lock();
        let data_path = self.bundle().data_dir();
        if let Err(e) = self.registry.save_to_dir(&data_path) {
            soulshale_plugin::warn!("dropeditor save drops.json failed: {e}");
        }
    }

    /// Saves drop tables and placed-block tracker to disk.
    pub fn save_all(&self) {
        let _io = self.save_lock.lock();
        let data_path = self.bundle().data_dir();
        if let Err(e) = self.registry.save_to_dir(&data_path) {
            soulshale_plugin::warn!("dropeditor save drops.json failed: {e}");
        }
        if let Err(e) = self.tracker.save_gzip(&data_path.join("blockTracker.json.gz")) {
            soulshale_plugin::warn!("dropeditor save blockTracker.json.gz failed: {e}");
        }
    }
}

/// Returns the world folder name for a loaded world handle.
#[must_use]
pub fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: host string pointer is valid for the duration of the `info` callback.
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

/// Serializes a string as a quoted SNBT string literal.
fn snbt_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Returns `true` when `u` is non-nil.
#[inline]
fn is_non_nil(u: Uuid) -> bool {
    u.hi != 0 || u.lo != 0
}

/// Creates a named GUI button item stack.
fn make_button(material: &str, name: &str, lore: &[String]) -> Option<ItemStack> {
    let key = Key::of(material).ok()?;
    let stack = ItemStack::new(key, 1).ok()?;
    let name_text = to_text(name);
    let _ = stack.set_component("minecraft:custom_name", &snbt_string(name_text.as_str()));
    if !lore.is_empty() {
        let lines: Vec<String> = lore
            .iter()
            .map(|l| snbt_string(to_text(l).as_str()))
            .collect();
        let _ = stack.set_component("minecraft:lore", &format!("[{}]", lines.join(",")));
    }
    Some(stack)
}

/// Creates one or more item stacks splitting amounts >64 cleanly so drops aren't lost.
fn make_items(item_id: &str, mut total: u32) -> Vec<ItemStack> {
    let mut out = Vec::new();
    let Ok(key) = Key::of(item_id) else {
        return out;
    };
    while total > 0 {
        let take = total.min(64);
        if let Ok(stack) = ItemStack::new(key, take) {
            out.push(stack);
        }
        total -= take;
    }
    out
}

/// Opens the root DropEditor category selector GUI (`Select drops to configure`).
pub fn open_main_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, player: Uuid) -> bool {
    let bundle = state.bundle();
    let mut menu = Menu::chest(3, to_text(&bundle.lang.gui.name5));
    if let Some(mob_btn) = make_button(
        "minecraft:zombie_head",
        &bundle.lang.gui.item_edit_mob_drops.name,
        &bundle.lang.gui.item_edit_mob_drops.lore,
    ) {
        menu = menu.set(11, mob_btn);
    }
    if let Some(blk_btn) = make_button(
        "minecraft:diamond_ore",
        &bundle.lang.gui.item_edit_block_drops.name,
        &bundle.lang.gui.item_edit_block_drops.lore,
    ) {
        menu = menu.set(15, blk_btn);
    }
    let Ok(container_id) = ctx.player(player).open(&menu) else {
        let _ = Player::new(player).send(to_text(&bundle.lang.messages.gui_not_ready));
        return false;
    };
    state.sessions.open(
        player,
        container_id,
        "dropeditor_main",
        MENU_TYPE_9X3,
        EditorSession {
            view: EditorView::Main,
        },
    );
    true
}

/// Opens the mob selection GUI (`Select mob!`).
pub fn open_mob_select_gui(state: &Arc<RuntimeState>, ctx: &Ctx<'_>, player: Uuid) -> bool {
    let bundle = state.bundle();
    let mut menu = Menu::chest(6, to_text(&bundle.lang.gui.name3));
    for (idx, mob_id) in COMMON_MOBS.iter().enumerate() {
        let name = bundle
            .lang
            .gui
            .item_edit_mob
            .name
            .replace("%s", short_id(mob_id));
        if let Some(btn) = make_button(
            "minecraft:paper",
            &name,
            &bundle.lang.gui.item_edit_mob.lore,
        ) {
            menu = menu.set(idx as u32, btn);
        }
    }
    if let Some(back) = make_button("minecraft:barrier", "&cBack", &[]) {
        menu = menu.set(49, back);
    }
    let Ok(container_id) = ctx.player(player).open(&menu) else {
        return false;
    };
    state.sessions.open(
        player,
        container_id,
        "dropeditor_mobs",
        MENU_TYPE_9X6,
        EditorSession {
            view: EditorView::MobSelect,
        },
    );
    true
}

/// Opens the options GUI for a specific mob or block target.
pub fn open_target_options_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    raw_id: &str,
    kind: TargetKind,
) -> bool {
    let id = normalize_id(raw_id);
    let bundle = state.bundle();
    let table = state.registry.get(&id).unwrap_or_else(|| match kind {
        TargetKind::Mob => DropTable::mob(),
        TargetKind::Block => DropTable::block(),
    });
    let mut menu = Menu::chest(3, to_text(&bundle.lang.gui.name2.replace("%s", short_id(&id))));

    // Slot 10: Set custom drops
    if let Some(btn) = make_button(
        "minecraft:chest",
        &bundle.lang.gui.item_set_drops.name,
        &bundle.lang.gui.item_set_drops.lore,
    ) {
        menu = menu.set(10, btn);
    }

    // Slot 12: Toggle vanilla drops
    let vanilla_state = if table.vanilla_drops { "&aON" } else { "&cOFF" };
    let vanilla_lore: Vec<String> = bundle
        .lang
        .gui
        .item_vanilla_drops
        .lore
        .iter()
        .map(|l| l.replace("%s", vanilla_state))
        .collect();
    if let Some(btn) = make_button(
        if table.vanilla_drops {
            "minecraft:lime_dye"
        } else {
            "minecraft:gray_dye"
        },
        &bundle.lang.gui.item_vanilla_drops.name,
        &vanilla_lore,
    ) {
        menu = menu.set(12, btn);
    }

    // Slot 14: Experience override info
    let xp_lore: Vec<String> = bundle
        .lang
        .gui
        .item_change_experience
        .lore
        .iter()
        .map(|l| l.replace("%d", &table.xp_override.to_string()))
        .collect();
    if let Some(btn) = make_button(
        "minecraft:experience_bottle",
        &bundle.lang.gui.item_change_experience.name,
        &xp_lore,
    ) {
        menu = menu.set(14, btn);
    }

    // Slot 16: Toggle spawner drops (for mobs)
    let spawner_state = if table.spawner_drops { "&aON" } else { "&cOFF" };
    if let Some(btn) = make_button(
        if table.spawner_drops {
            "minecraft:emerald"
        } else {
            "minecraft:redstone"
        },
        &bundle.lang.gui.item_spawnreason.name,
        &[format!("&eSpawner drops: {spawner_state}")],
    ) {
        menu = menu.set(16, btn);
    }

    // Slot 22: Back button
    if let Some(back) = make_button("minecraft:barrier", "&cBack", &[]) {
        menu = menu.set(22, back);
    }

    let Ok(container_id) = ctx.player(player).open(&menu) else {
        return false;
    };
    state.sessions.open(
        player,
        container_id,
        "dropeditor_options",
        MENU_TYPE_9X3,
        EditorSession {
            view: EditorView::TargetOptions { id, kind },
        },
    );
    true
}

/// Opens the 6-row drop items editor GUI (`Put items in!`).
pub fn open_drop_items_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    raw_id: &str,
    kind: TargetKind,
) -> bool {
    let id = normalize_id(raw_id);
    let bundle = state.bundle();
    let table = state.registry.get(&id).unwrap_or_else(|| match kind {
        TargetKind::Mob => DropTable::mob(),
        TargetKind::Block => DropTable::block(),
    });
    let mut menu = Menu::chest(6, to_text(&bundle.lang.gui.name));

    for (idx, entry) in table.drops.iter().take(45).enumerate() {
        let lore = vec![
            format!("&eChance: &a{:.1}%", entry.chance),
            format!("&eAmount: &f{}-{}", entry.min_amount, entry.max_amount),
        ];
        if let Some(item) = make_button(&entry.item_id, short_id(&entry.item_id), &lore) {
            menu = menu.set(idx as u32, item);
        }
    }

    if let Some(save) = make_button("minecraft:lime_concrete", "&aSave & Close", &[]) {
        menu = menu.set(49, save);
    }
    if let Some(back) = make_button("minecraft:barrier", "&cBack", &[]) {
        menu = menu.set(45, back);
    }

    let Ok(container_id) = ctx.player(player).open(&menu) else {
        return false;
    };
    state.sessions.open(
        player,
        container_id,
        "dropeditor_items",
        MENU_TYPE_9X6,
        EditorSession {
            view: EditorView::DropItems { id, kind },
        },
    );
    true
}

/// Preserves existing `DropEntry` metadata (`chance`, `min_amount`, `max_amount`,
/// `permission`, `worlds`, `scale_with_enchant`) when saving the read-only preview GUI.
fn save_drop_items_from_container(
    state: &Arc<RuntimeState>,
    _ctx: &Ctx<'_>,
    _container_id: u32,
    id: &str,
    kind: TargetKind,
) {
    state.registry.edit_or_create(id, kind, |t| {
        t.target_kind = kind;
    });
    state.save_tables();
}

/// Registers all event listeners for `dropeditor`.
pub fn register_events(load: &mut Load<crate::DropEditor, Concurrent>) -> Result<()> {
    // Track spawner-originated mobs (bounded cap to prevent leak on despawn/void).
    load.on::<event::EntitySpawn>().handle(|plugin, _ctx, e| {
        if e.reason() == spawn_reason::SPAWNER {
            let mut mobs = plugin.state.spawner_mobs.write();
            if mobs.len() >= 100_000 {
                mobs.clear();
            }
            mobs.insert(abi_support::PlayerKey::from(e.entity()));
        }
        Ok(())
    })?;

    // Track player-placed blocks only when that block has a custom drop table configured.
    load.on::<event::BlockPlace>().handle(|plugin, _ctx, e| {
        let block_id = raw::blocks::state_type(e.state())
            .ok()
            .and_then(|k| Key::from_raw(k).name().ok());
        if let Some(ref bid) = block_id
            && plugin.state.registry.get(bid).is_none()
        {
            return Ok(());
        }
        if let Some(world_name) = world_folder_name(e.world()) {
            let p = e.pos();
            plugin
                .state
                .tracker
                .mark_placed(&world_name, TrackedPos { x: p.x, y: p.y, z: p.z });
        }
        Ok(())
    })?;

    // Roll custom drops on entity death.
    load.on::<event::EntityDrops>().handle(|plugin, _ctx, e| {
        let Ok(kind_name) = Key::from_raw(e.kind()).name() else {
            return Ok(());
        };
        let entity_key = abi_support::PlayerKey::from(e.entity());
        let from_spawner = plugin.state.spawner_mobs.write().remove(&entity_key);

        let Some(table) = plugin.state.registry.get(&kind_name) else {
            return Ok(());
        };
        if table.target_kind != TargetKind::Mob {
            return Ok(());
        }

        let bundle = plugin.state.bundle();
        let world_name = world_folder_name(e.world()).unwrap_or_else(|| "world".to_owned());
        let killer = e.killer();
        let by_player = is_non_nil(killer);
        let has_perm = |perm: &str| {
            if !by_player {
                false
            } else {
                Player::new(killer).has_permission(perm).unwrap_or(false)
            }
        };
        let ctx = RollContext {
            world: &world_name,
            enchant_level: 0,
            allow_enchant_scaling: bundle.config.use_loot_enchantment,
            by_player,
            from_spawner,
            custom_only_for_players: bundle.config.allow_custom_drops_only_for_players,
            has_permission: &has_perm,
        };
        let mut rng = rand::rng();
        let result = roll_table(&table, &ctx, &mut rng);

        if result.xp_override >= 0 {
            e.set_experience(result.xp_override);
        }

        let mut final_handles = Vec::new();
        if result.keep_vanilla {
            for item in e.drops() {
                final_handles.push(item.handle());
            }
        }
        let mut owned = Vec::new();
        for rolled in result.items {
            for stack in make_items(&rolled.item_id, rolled.amount) {
                final_handles.push(stack.handle());
                owned.push(stack);
            }
        }
        e.set_drops(&final_handles);
        drop(owned);
        Ok(())
    })?;

    // Roll custom drops on block break (skipping player-placed blocks).
    load.on::<event::BlockDrop>().handle(|plugin, _ctx, e| {
        let world_name = world_folder_name(e.world()).unwrap_or_else(|| "world".to_owned());
        let p = e.pos();
        let tracked = TrackedPos {
            x: p.x,
            y: p.y,
            z: p.z,
        };
        if plugin.state.tracker.consume_if_placed(&world_name, tracked) {
            return Ok(());
        }

        let Ok(block_key) = raw::blocks::state_type(e.state()) else {
            return Ok(());
        };
        let Ok(block_id) = Key::from_raw(block_key).name() else {
            return Ok(());
        };
        let Some(table) = plugin.state.registry.get(&block_id) else {
            return Ok(());
        };
        if table.target_kind != TargetKind::Block {
            return Ok(());
        }

        let bundle = plugin.state.bundle();
        let player = e.player();
        let by_player = is_non_nil(player);
        let has_perm = |perm: &str| {
            if !by_player {
                false
            } else {
                Player::new(player).has_permission(perm).unwrap_or(false)
            }
        };
        let rctx = RollContext {
            world: &world_name,
            enchant_level: 0,
            allow_enchant_scaling: bundle.config.use_fortune_enchantment,
            by_player,
            from_spawner: false,
            custom_only_for_players: bundle.config.allow_custom_drops_only_for_players,
            has_permission: &has_perm,
        };
        let mut rng = rand::rng();
        let result = roll_table(&table, &rctx, &mut rng);

        if result.xp_override >= 0 {
            e.set_experience(result.xp_override);
        }

        let mut final_handles = Vec::new();
        if result.keep_vanilla {
            for item in e.drops() {
                final_handles.push(item.handle());
            }
        }
        let mut owned = Vec::new();
        for rolled in result.items {
            for stack in make_items(&rolled.item_id, rolled.amount) {
                final_handles.push(stack.handle());
                owned.push(stack);
            }
        }
        e.set_drops(&final_handles);
        drop(owned);
        Ok(())
    })?;

    // Interactive Chest GUI drag & click handling.
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if plugin
            .state
            .sessions
            .matches_menu_type(player, e.menu_type())
        {
            e.cancel();
        }
        Ok(())
    })?;

    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin
            .state
            .sessions
            .matches_menu_type(player, e.menu_type())
        {
            return Ok(());
        }
        let Some(session) = plugin.state.sessions.get_cloned(player) else {
            return Ok(());
        };
        let slot = e.slot();
        match session.data.view {
            EditorView::Main => {
                e.cancel();
                match slot {
                    11 => {
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_mob_select_gui(&st, pctx, player);
                            Ok(())
                        });
                    }
                    15 => {
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_target_options_gui(
                                &st,
                                pctx,
                                player,
                                "minecraft:diamond_ore",
                                TargetKind::Block,
                            );
                            Ok(())
                        });
                    }
                    _ => {}
                }
            }
            EditorView::MobSelect => {
                e.cancel();
                if slot == 49 {
                    let st = Arc::clone(&plugin.state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = open_main_gui(&st, pctx, player);
                        Ok(())
                    });
                } else if (0..COMMON_MOBS.len() as i32).contains(&slot)
                    && let Some(&mob_id) = COMMON_MOBS.get(slot as usize)
                {
                    let st = Arc::clone(&plugin.state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = open_target_options_gui(
                            &st,
                            pctx,
                            player,
                            mob_id,
                            TargetKind::Mob,
                        );
                        Ok(())
                    });
                }
            }
            EditorView::TargetOptions { id, kind } => {
                e.cancel();
                let bundle = plugin.state.bundle();
                match slot {
                    10 => {
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_drop_items_gui(&st, pctx, player, &id, kind);
                            Ok(())
                        });
                    }
                    12 => {
                        let on = plugin.state.registry.edit_or_create(&id, kind, |t| {
                            t.vanilla_drops = !t.vanilla_drops;
                            t.vanilla_drops
                        });
                        plugin.state.save_tables();
                        let msg = if on {
                            &bundle.lang.messages.turned_on_vanilla_drops
                        } else {
                            &bundle.lang.messages.turned_off_vanilla_drops
                        };
                        let _ = Player::new(player).send(to_text(msg));
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_target_options_gui(&st, pctx, player, &id, kind);
                            Ok(())
                        });
                    }
                    16 => {
                        let on = plugin.state.registry.edit_or_create(&id, kind, |t| {
                            t.spawner_drops = !t.spawner_drops;
                            t.spawner_drops
                        });
                        plugin.state.save_tables();
                        let msg = if on {
                            &bundle.lang.messages.turned_on_spawner_drops
                        } else {
                            &bundle.lang.messages.turned_off_spawner_drops
                        };
                        let _ = Player::new(player).send(to_text(msg));
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_target_options_gui(&st, pctx, player, &id, kind);
                            Ok(())
                        });
                    }
                    22 => {
                        let st = Arc::clone(&plugin.state);
                        abi_support::menu::defer_on_player(player, move |pctx| {
                            let _ = open_main_gui(&st, pctx, player);
                            Ok(())
                        });
                    }
                    _ => {}
                }
            }
            EditorView::DropItems { id, kind } => {
                // Cancel ALL clicks in DropItems preview GUI so preview items can never be stolen.
                e.cancel();
                if slot == 45 {
                    let st = Arc::clone(&plugin.state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = open_target_options_gui(&st, pctx, player, &id, kind);
                        Ok(())
                    });
                } else if slot == 49 {
                    save_drop_items_from_container(
                        &plugin.state,
                        ctx,
                        session.container_id,
                        &id,
                        kind,
                    );
                    let bundle = plugin.state.bundle();
                    let msg = bundle
                        .lang
                        .messages
                        .saved_drops
                        .replace("%s", short_id(&id));
                    let _ = Player::new(player).send(to_text(&msg));
                    let st = Arc::clone(&plugin.state);
                    abi_support::menu::defer_on_player(player, move |pctx| {
                        let _ = open_target_options_gui(&st, pctx, player, &id, kind);
                        Ok(())
                    });
                }
            }
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, _ctx, e| {
        let _ = plugin
            .state
            .sessions
            .close_if_container(e.player(), e.container());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        plugin.state.sessions.close(e.player());
        Ok(())
    })?;

    Ok(())
}
