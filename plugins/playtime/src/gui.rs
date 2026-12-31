//! Interactive Chest GUIs powered by `abi_support::menu::OpenMenuTracker`:
//! - Top Playtime Leaderboard (`top`, `topday`, `topmonth`)
//! - Rewards Main Menu (Constant, Unique, Session, Daily, Streaks)
//! - Reward Type Browser Menu (paginated, claim-on-click, prev/next/back/refresh)

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::ffi::uuid_to_bytes;
use abi_support::menu::OpenMenuTracker;
use parking_lot::RwLock;
use soulshale_plugin::abi::commands as abi_cmd;
use soulshale_plugin::abi::events::menu_flag;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, ItemMeta, ItemStack, Load, LockedSlots, Menu, Owner, Player, Uuid, World, event,
    raw, scheduler,
};
use uuid::Uuid as StdUuid;

use crate::config::{GuiItemDef, LoadedBundle, RewardType};
use crate::placeholders::PlaceholderState;
use crate::rewards::{HostPermissionChecker, RewardStatus, claim_reward, evaluate_reward};
use crate::storage::{PlayTimeStorage, TopEntry};
use crate::text::{format_duration, now_secs, replace_vars, to_text};

/// Top leaderboard view mode.
#[derive(Clone, Debug)]
pub enum TopMode {
    /// All-time top playtime.
    Overall,
    /// Specific ISO day (`YYYY-MM-DD`).
    Day(String),
    /// Specific ISO month (`YYYY-MM`).
    Month(String),
}

/// Active GUI screen type tracked in [`OpenMenuTracker`].
#[derive(Clone, Debug)]
pub enum GuiKind {
    /// `/pt top` / `topday` / `topmonth`.
    Top { mode: TopMode, limit: usize },
    /// `/pt rewards` category hub.
    RewardsMain,
    /// Per-category reward browser.
    RewardsType { reward_type: RewardType, page: usize },
}

/// Action attached to a clickable slot.
#[derive(Clone, Debug)]
pub enum SlotAction {
    /// No-op / decorative slot.
    None,
    /// Closes the open inventory.
    Close,
    /// Opens a reward category browser.
    OpenType(RewardType),
    /// Navigates back to the rewards main menu.
    BackToRewardsMain,
    /// Changes page in the current reward type menu.
    ChangePage { reward_type: RewardType, page: usize },
    /// Refreshes the current reward type menu.
    RefreshType { reward_type: RewardType, page: usize },
    /// Attempts to claim a reward.
    ClaimReward { reward_type: RewardType, id: String, page: usize },
    /// Executes a console command (replacing `%player%`).
    ConsoleCommand(String),
    /// Executes a command as the clicking player (replacing `%player%`).
    PlayerCommand(String),
    /// Sends a URL message in chat.
    OpenUrl { url: String, label: Option<String> },
}

/// Per-player open GUI session state.
#[derive(Clone, Debug)]
pub struct PlayTimeMenuSession {
    /// Total slot count of the open container.
    pub menu_size: u32,
    /// Kind of menu currently open.
    pub kind: GuiKind,
    /// Slot index -> action.
    pub actions: HashMap<u32, SlotAction>,
}

/// Shared runtime state held by `PlayTime`.
#[derive(Debug)]
pub struct RuntimeState {
    /// Plugin data directory (`plugins/playtime`).
    pub data_dir: PathBuf,
    /// Hot-reloadable config bundle.
    pub bundle: RwLock<Arc<LoadedBundle>>,
    /// Persistent YAML storage.
    pub storage: Arc<PlayTimeStorage>,
    /// Active menu sessions.
    pub sessions: OpenMenuTracker<PlayTimeMenuSession>,
    /// Shared placeholder resolver state.
    pub placeholder_state: Arc<PlaceholderState>,
}

impl RuntimeState {
    /// Returns a cloned `Arc` to the current config bundle.
    #[must_use]
    pub fn bundle(&self) -> Arc<LoadedBundle> {
        Arc::clone(&self.bundle.read())
    }

    /// Hot-reloads `config.yml`, `messages.yml`, `rewards/*.yml`, and YAML storage files.
    pub fn reload(&self) -> std::result::Result<(), crate::error::PlayTimeError> {
        let dir = self.bundle().config_dir.clone();
        let new_bundle = Arc::new(LoadedBundle::load_from_dir(&dir)?);
        *self.bundle.write() = Arc::clone(&new_bundle);
        *self.placeholder_state.bundle.write() = new_bundle;
        let _ = self.storage.save_if_dirty();
        self.storage.load_all()?;
        Ok(())
    }
}

/// Opens the Top Playtime Leaderboard GUI.
pub fn open_top_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    mode: TopMode,
    limit: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let cfg = &bundle.config.guis.top;
    let settings = &bundle.config.settings;
    let effective_limit = limit.clamp(1, 45);

    let (title, entries): (String, Vec<TopEntry>) = match &mode {
        TopMode::Overall => (
            cfg.title.clone(),
            state.storage.top_overall(effective_limit),
        ),
        TopMode::Day(date) => (
            replace_vars(&cfg.title_range, &[("%from%", date), ("%to%", date)]),
            state.storage.top_day(date, effective_limit),
        ),
        TopMode::Month(month) => (
            replace_vars(&cfg.title_range, &[("%from%", month), ("%to%", month)]),
            state.storage.top_month(month, effective_limit),
        ),
    };

    let rows: u32 = if effective_limit <= 9 {
        3
    } else if effective_limit <= 14 {
        4
    } else {
        6
    };
    let size = rows * 9;
    let mut menu = Menu::chest(rows, to_text(&title));
    let mut actions = HashMap::new();

    if cfg.border.enabled
        && let Some(border_item) = build_item_from_def(&cfg.border.item)
    {
        for slot in border_slots(size) {
            if let Ok(cloned) = border_item.try_clone() {
                menu = menu.set(slot, cloned);
            }
        }
    }

    let inner_slots = interior_slots(size);
    for (idx, entry) in entries.iter().enumerate() {
        let Some(&slot) = inner_slots.get(idx) else {
            break;
        };
        let pos_str = (idx + 1).to_string();
        let time_str = format_duration(entry.seconds, settings);
        let name = replace_vars(
            &cfg.player_name_format,
            &[
                ("%position%", &pos_str),
                ("%player%", &entry.name),
                ("%playtime%", &time_str),
            ],
        );
        let lore_line = replace_vars(
            &cfg.player_time_format,
            &[
                ("%position%", &pos_str),
                ("%player%", &entry.name),
                ("%playtime%", &time_str),
            ],
        );
        if let Some(item) = build_stack("minecraft:player_head", &name, &[to_text(&lore_line)], false)
        {
            menu = menu.set(slot, item);
        }
        actions.insert(slot, SlotAction::None);
    }

    if entries.is_empty()
        && let Some(empty) = build_stack(
            "minecraft:barrier",
            "&cNo playtime data yet",
            &[to_text("&7Play on the server to appear here!")],
            false,
        )
    {
        menu = menu.set(size / 2, empty);
    }

    for def in cfg.items.values() {
        if def.slot < size {
            if let Some(item) = build_item_from_def(def) {
                menu = menu.set(def.slot, item);
            }
            actions.insert(def.slot, action_from_def(def));
        }
    }
    for def in &cfg.extras {
        if def.slot < size {
            if let Some(item) = build_item_from_def(def) {
                menu = menu.set(def.slot, item);
            }
            actions.insert(def.slot, action_from_def(def));
        }
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    let menu_type = format!("minecraft:generic_9x{rows}");
    state.sessions.open(
        viewer,
        container_id,
        "playtime_top",
        menu_type,
        PlayTimeMenuSession {
            menu_size: size,
            kind: GuiKind::Top {
                mode,
                limit: effective_limit,
            },
            actions,
        },
    );
    Ok(())
}

/// Opens the Rewards Main Menu GUI.
pub fn open_rewards_main_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
) -> Result<()> {
    let bundle = state.bundle();
    let cfg = &bundle.config.guis.rewards_main;
    let size = cfg.size.clamp(9, 54);
    let rows = (size / 9).max(1);
    let mut menu = Menu::chest(rows, to_text(&cfg.title));
    let mut actions = HashMap::new();

    if cfg.border.enabled
        && let Some(border_item) = build_item_from_def(&cfg.border.item)
    {
        for slot in border_slots(size) {
            if let Ok(cloned) = border_item.try_clone() {
                menu = menu.set(slot, cloned);
            }
        }
    }

    for def in cfg.items.values() {
        if def.slot < size {
            if let Some(item) = build_item_from_def(def) {
                menu = menu.set(def.slot, item);
            }
            actions.insert(def.slot, action_from_def(def));
        }
    }
    for def in &cfg.extras {
        if def.slot < size {
            if let Some(item) = build_item_from_def(def) {
                menu = menu.set(def.slot, item);
            }
            actions.insert(def.slot, action_from_def(def));
        }
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    let menu_type = format!("minecraft:generic_9x{rows}");
    state.sessions.open(
        viewer,
        container_id,
        "playtime_rewards_main",
        menu_type,
        PlayTimeMenuSession {
            menu_size: size,
            kind: GuiKind::RewardsMain,
            actions,
        },
    );
    Ok(())
}

/// Opens a paginated Reward Type Browser GUI (`constant`, `unique`, `session`, `daily`, `streaks`).
pub fn open_rewards_type_gui(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    reward_type: RewardType,
    page: usize,
) -> Result<()> {
    let bundle = state.bundle();
    let cfg = &bundle.config.guis.rewards_type;
    let size = cfg.size.clamp(9, 54);
    let rows = (size / 9).max(1);
    let type_name = cfg.type_name(reward_type);
    let title = replace_vars(&cfg.title_format, &[("%type%", &type_name)]);

    let mut menu = Menu::chest(rows, to_text(&title));
    let mut actions = HashMap::new();

    let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
    let snap = state.storage.snapshot(std_uuid).unwrap_or_default();
    let perms = HostPermissionChecker::new(viewer);

    let mut has_next = false;
    if let Some(cat) = bundle.rewards.get(&reward_type) {
        for r in &cat.rewards {
            if r.page > page {
                has_next = true;
                continue;
            }
            if r.page != page || r.slot >= 45 || r.slot >= size {
                continue;
            }
            let eval = evaluate_reward(&bundle, &state.storage, &snap, r, &perms);
            let dur_str = format!("{}m", r.streak_duration_minutes);
            let days_str = r.streak_days.to_string();
            let days_played_str = eval.days_played.to_string();
            let vars = [
                ("%interval%", r.gui_interval.as_str()),
                ("%progress%", eval.progress_text.as_str()),
                ("%reward%", r.reward_desc.as_str()),
                ("%duration%", dur_str.as_str()),
                ("%days%", days_str.as_str()),
                ("%days_played%", days_played_str.as_str()),
            ];

            let (mat, raw_name, raw_lore) = match (&r.achieved, eval.status) {
                (Some(ov), RewardStatus::Claimed) => {
                    (ov.material.as_str(), ov.name.as_str(), &ov.lore)
                }
                _ => (r.material.as_str(), r.name.as_str(), &r.lore),
            };

            let status_line = match eval.status {
                RewardStatus::Claimed => &cfg.status_claimed,
                RewardStatus::Eligible => {
                    if bundle.config.settings.rewards.auto_claim_enabled {
                        &cfg.status_eligible_auto
                    } else {
                        &cfg.status_eligible_click
                    }
                }
                RewardStatus::MissingPermission => "&cNo permission",
                RewardStatus::NotEligible => &cfg.status_not_eligible,
            };

            let name = replace_vars(raw_name, &vars);
            let mut lore: Vec<Text> = raw_lore
                .iter()
                .map(|l| to_text(&replace_vars(l, &vars)))
                .collect();
            lore.push(to_text(""));
            lore.push(to_text(status_line));

            if let Some(item) = build_stack(&normalize_material(mat), &name, &lore, false) {
                menu = menu.set(r.slot, item);
            }
            if eval.status == RewardStatus::Eligible {
                actions.insert(
                    r.slot,
                    SlotAction::ClaimReward {
                        reward_type,
                        id: r.id.clone(),
                        page,
                    },
                );
            } else {
                actions.insert(r.slot, SlotAction::None);
            }
        }

        for mi in &cat.menu_items {
            if mi.slot < size {
                if let Some(item) = build_item_from_def(mi) {
                    menu = menu.set(mi.slot, item);
                }
                actions.insert(mi.slot, SlotAction::None);
            }
        }
    }

    if page > 0 && cfg.prev.slot < size {
        if let Some(item) = build_item_from_def(&cfg.prev) {
            menu = menu.set(cfg.prev.slot, item);
        }
        actions.insert(
            cfg.prev.slot,
            SlotAction::ChangePage {
                reward_type,
                page: page - 1,
            },
        );
    }
    if has_next && cfg.next.slot < size {
        if let Some(item) = build_item_from_def(&cfg.next) {
            menu = menu.set(cfg.next.slot, item);
        }
        actions.insert(
            cfg.next.slot,
            SlotAction::ChangePage {
                reward_type,
                page: page + 1,
            },
        );
    }
    if cfg.back.slot < size {
        if let Some(item) = build_item_from_def(&cfg.back) {
            menu = menu.set(cfg.back.slot, item);
        }
        actions.insert(cfg.back.slot, SlotAction::BackToRewardsMain);
    }
    if cfg.refresh.slot < size {
        if let Some(item) = build_item_from_def(&cfg.refresh) {
            menu = menu.set(cfg.refresh.slot, item);
        }
        actions.insert(cfg.refresh.slot, SlotAction::RefreshType { reward_type, page });
    }

    let container_id = ctx.player(viewer).open(&menu)?;
    let menu_type = format!("minecraft:generic_9x{rows}");
    state.sessions.open(
        viewer,
        container_id,
        "playtime_rewards_type",
        menu_type,
        PlayTimeMenuSession {
            menu_size: size,
            kind: GuiKind::RewardsType { reward_type, page },
            actions,
        },
    );
    Ok(())
}

/// Registers inventory click/drag/close and player join/leave/activity events.
pub fn register_events(load: &mut Load<crate::PlayTime, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if !plugin.state.sessions.matches_menu_type(viewer, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.state.sessions.get_cloned(viewer) else {
            return Ok(());
        };
        LockedSlots::top(session.data.menu_size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let Some(action) = session.data.actions.get(&slot).cloned() else {
            return Ok(());
        };
        handle_slot_action(&plugin.state, ctx, viewer, action);
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let viewer = e.player();
        if let Some(session) = plugin.state.sessions.get_cloned(viewer)
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.menu_size).guard_drag(e);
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

    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, e| {
        let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
        let world = player_world_name(e.player());
        plugin
            .state
            .storage
            .on_join(std_uuid, e.name(), &world, now_secs());
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
        plugin.state.sessions.close(e.player());
        plugin.state.storage.on_leave(std_uuid);
        let _ = plugin.state.storage.save_if_dirty();
        Ok(())
    })?;

    load.on::<event::PlayerMove>().handle(|plugin, _ctx, e| {
        let from = e.from();
        let to = e.to();
        // Fast-path: ignore pure head rotation / sub-block movement packets.
        if from.pos.x.floor() as i32 == to.pos.x.floor() as i32
            && from.pos.y.floor() as i32 == to.pos.y.floor() as i32
            && from.pos.z.floor() as i32 == to.pos.z.floor() as i32
        {
            return Ok(());
        }
        let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
        let world = player_world_name(e.player());
        plugin
            .state
            .storage
            .mark_active(std_uuid, Some(&world), now_secs());
        Ok(())
    })?;

    load.on::<event::PlayerChat>().handle(|plugin, _ctx, e| {
        let std_uuid = StdUuid::from_bytes(uuid_to_bytes(e.player()));
        plugin.state.storage.mark_active(std_uuid, None, now_secs());
        Ok(())
    })?;

    Ok(())
}

fn handle_slot_action(
    state: &Arc<RuntimeState>,
    ctx: &Ctx<'_>,
    viewer: Uuid,
    action: SlotAction,
) {
    match action {
        SlotAction::None => {}
        SlotAction::Close => {
            state.sessions.close(viewer);
            abi_support::menu::defer_close_menu(viewer);
        }
        SlotAction::OpenType(rt) => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_rewards_type_gui(&st, pctx, viewer, rt, 0);
                Ok(())
            });
        }
        SlotAction::BackToRewardsMain => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_rewards_main_gui(&st, pctx, viewer);
                Ok(())
            });
        }
        SlotAction::ChangePage { reward_type, page }
        | SlotAction::RefreshType { reward_type, page } => {
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_rewards_type_gui(&st, pctx, viewer, reward_type, page);
                Ok(())
            });
        }
        SlotAction::ClaimReward {
            reward_type,
            id,
            page,
        } => {
            let bundle = state.bundle();
            let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
            if let (Some(snap), Some(reward)) = (
                state.storage.snapshot(std_uuid),
                bundle.find_reward(reward_type, &id),
            ) {
                let perms = HostPermissionChecker::new(viewer);
                let eval = evaluate_reward(&bundle, &state.storage, &snap, reward, &perms);
                if eval.status == RewardStatus::Eligible {
                    let _ = claim_reward(&bundle, &state.storage, std_uuid, viewer, &snap, reward);
                }
            }
            let st = Arc::clone(state);
            abi_support::menu::defer_on_player(viewer, move |pctx| {
                let _ = open_rewards_type_gui(&st, pctx, viewer, reward_type, page);
                Ok(())
            });
        }
        SlotAction::ConsoleCommand(cmd) => {
            let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
            let name = state
                .storage
                .snapshot(std_uuid)
                .map_or_else(String::new, |s| s.name);
            let rendered = cmd.replace("%player%", &name);
            let _ = soulshale_plugin::run_console(rendered.trim_start_matches('/'));
        }
        SlotAction::PlayerCommand(cmd) => {
            let std_uuid = StdUuid::from_bytes(uuid_to_bytes(viewer));
            let name = state
                .storage
                .snapshot(std_uuid)
                .map_or_else(String::new, |s| s.name);
            let rendered = cmd
                .replace("%player%", &name)
                .trim_start_matches('/')
                .to_owned();
            if let Ok(info) = Player::new(viewer).info() {
                let sender = abi_cmd::Sender {
                    size: soulshale_plugin::abi::size_of::<abi_cmd::Sender>(),
                    kind: abi_cmd::sender::PLAYER,
                    entity: viewer,
                    world: info.world,
                    pos: Vec3 {
                        x: 0.0,
                        y: 0.0,
                        z: 0.0,
                    },
                    answer: 0,
                    typed: 0,
                };
                if raw::commands::run(ctx, info.world, &sender, &rendered).is_err() {
                    let _ = scheduler::run_on(Owner::of_entity(viewer), 0, move |pctx| {
                        if let Ok(pinfo) = Player::new(viewer).info() {
                            let s = abi_cmd::Sender {
                                size: soulshale_plugin::abi::size_of::<abi_cmd::Sender>(),
                                kind: abi_cmd::sender::PLAYER,
                                entity: viewer,
                                world: pinfo.world,
                                pos: Vec3 {
                                    x: 0.0,
                                    y: 0.0,
                                    z: 0.0,
                                },
                                answer: 0,
                                typed: 0,
                            };
                            let _ = raw::commands::run(pctx, pinfo.world, &s, &rendered);
                        }
                        Ok(())
                    });
                }
            }
        }
        SlotAction::OpenUrl { url, label } => {
            let text = label.unwrap_or_else(|| url.clone());
            let _ = Player::new(viewer).send(to_text(&format!("&b{text}&7: &f{url}")));
        }
    }
}

fn action_from_def(def: &GuiItemDef) -> SlotAction {
    match def.action.trim().to_ascii_lowercase().as_str() {
        "close" => SlotAction::Close,
        "open-type" => def.reward_type.map_or(SlotAction::None, SlotAction::OpenType),
        "run-command" => def
            .command
            .clone()
            .map_or(SlotAction::None, SlotAction::ConsoleCommand),
        "player-command" => def
            .command
            .clone()
            .map_or(SlotAction::None, SlotAction::PlayerCommand),
        "open-url" => def.url.clone().map_or(SlotAction::None, |url| {
            SlotAction::OpenUrl {
                url,
                label: def.url_label.clone(),
            }
        }),
        _ => SlotAction::None,
    }
}

fn build_item_from_def(def: &GuiItemDef) -> Option<ItemStack> {
    let lore: Vec<Text> = def.lore.iter().map(|l| to_text(l)).collect();
    let stack = build_stack(&normalize_material(&def.material), &def.name, &lore, def.glow)?;
    if let Some(cmd) = def.custom_model_data {
        let _ = stack.set_component(
            "minecraft:custom_model_data",
            &format!("{{floats:[{cmd}.0f]}}"),
        );
    }
    Some(stack)
}

fn build_stack(material: &str, name: &str, lore: &[Text], glint: bool) -> Option<ItemStack> {
    let stack = ItemStack::of(material, 1)
        .or_else(|_| ItemStack::of("minecraft:stone", 1))
        .ok()?;
    let mut meta = ItemMeta::new()
        .name(to_text(name))
        .hide("minecraft:attribute_modifiers")
        .hide("minecraft:enchantments");
    if !lore.is_empty() {
        meta = meta.lore(lore.to_vec());
    }
    for (comp, snbt) in meta.components() {
        let _ = stack.set_component(&comp, &snbt);
    }
    if glint {
        let _ = stack.set_component("minecraft:enchantment_glint_override", "true");
    }
    Some(stack)
}

fn normalize_material(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.contains(':') {
        lower
    } else {
        format!("minecraft:{lower}")
    }
}

fn border_slots(size: u32) -> Vec<u32> {
    let rows = size / 9;
    let mut out = Vec::new();
    for r in 0..rows {
        for c in 0..9 {
            if r == 0 || r + 1 == rows || c == 0 || c == 8 {
                out.push(r * 9 + c);
            }
        }
    }
    out
}

fn interior_slots(size: u32) -> Vec<u32> {
    let rows = size / 9;
    let mut out = Vec::new();
    for r in 1..rows.saturating_sub(1) {
        for c in 1..8 {
            out.push(r * 9 + c);
        }
    }
    if out.is_empty() {
        (0..size).collect()
    } else {
        out
    }
}

fn player_world_name(player: Uuid) -> String {
    let Ok(pos) = Player::new(player).position() else {
        return String::from("world");
    };
    let mut name = String::from("world");
    let _ = World(pos.world).info(|info| {
        // SAFETY: Host string slice is valid for the duration of the callback.
        if let Ok(folder) = unsafe { abi_support::ffi::read_str(info.folder) }
            && !folder.is_empty()
        {
            name = folder.to_owned();
        }
    });
    name
}
