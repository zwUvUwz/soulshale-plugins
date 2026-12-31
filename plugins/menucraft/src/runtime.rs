//! Live Soulshale menu runtime: priority resolution, open/refresh/close lifecycle,
//! click dispatch, periodic `update_interval` timers, and action execution.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use abi_support::menu::{OpenMenuTracker, PlayerKey};
use parking_lot::RwLock;
use soulshale_plugin::abi::commands as abi_cmd;
use soulshale_plugin::abi::events::{click, menu_flag};
use soulshale_plugin::abi::inventories::holder;
use soulshale_plugin::abi::players::sound_source;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    Concurrent, Load, LockedSlots, Menu, Player, Result, Text, Uuid, World, event, prop, raw,
    scheduler, services,
};

use crate::actions::{self, ActionHost, ParsedAction};
use crate::config::{MenuRegistry, MetaStore, MetaValue};
use crate::items::build_item_stack;
use crate::requirements::{self, InventoryItemInfo, RequirementContext};
use crate::schema::{ClickKind, GuiMenuConfig};

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Shared runtime state held inside [`crate::MenuCraft`].
#[derive(Debug)]
pub struct MenuState {
    /// Loaded menu registry.
    pub registry: RwLock<MenuRegistry>,
    /// Multi-language catalog (`lang/en.yml`, `lang/vi.yml`).
    pub i18n: Arc<I18n>,
    /// Persistent player metadata store (`[meta]` / `has meta`).
    pub meta: RwLock<MetaStore>,
    /// Active open plugin menus keyed by player UUID.
    pub sessions: OpenMenuTracker<MenuSessionData>,
    /// Active periodic update timers keyed by player UUID.
    pub update_tasks: RwLock<HashMap<PlayerKey, scheduler::TaskId>>,
    /// Path to `meta.json`.
    pub meta_path: PathBuf,
    /// Plugin data directory.
    pub data_dir: PathBuf,
}

/// Per-player open menu session metadata.
#[derive(Clone, Debug)]
pub struct MenuSessionData {
    /// Lowercase menu id.
    pub menu_id: String,
    /// Menu inventory size (multiple of 9, 9..=54).
    pub menu_size: u32,
    /// Positional args passed when opening this menu.
    pub args: Vec<String>,
    /// Effective slot -> resolved item index inside `menu.items`.
    pub slot_items: HashMap<u32, usize>,
}

impl MenuState {
    /// Creates a new state loading menus from `config_dir` and meta from `data_dir/meta.json`.
    pub fn new(data_dir: PathBuf) -> Self {
        let config_dir = MenuRegistry::resolve_config_dir(&data_dir);
        let registry = MenuRegistry::load_from_dir(&config_dir).unwrap_or_else(|e| {
            let mut r = MenuRegistry {
                config_dir,
                ..MenuRegistry::default()
            };
            r.warnings.push(e);
            r
        });
        let meta_path = data_dir.join("meta.json");
        let meta = MetaStore::load(&meta_path);
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        Self {
            registry: RwLock::new(registry),
            i18n,
            meta: RwLock::new(meta),
            sessions: OpenMenuTracker::new(),
            update_tasks: RwLock::new(HashMap::new()),
            meta_path,
            data_dir,
        }
    }

    /// Saves player metadata to disk (best effort).
    pub fn save_meta(&self) {
        let snapshot = self.meta.read().clone();
        if let Err(e) = snapshot.save(&self.meta_path) {
            soulshale_plugin::warn!("menucraft failed to save meta.json: {e}");
        }
    }

    /// Cancels any active periodic refresh timer for `player`.
    pub fn cancel_update_task(&self, player: Uuid) {
        if let Some(task) = self.update_tasks.write().remove(&PlayerKey::from(player)) {
            let _ = task.cancel();
        }
    }

    /// Cancels all active periodic refresh timers (used on reload/disable).
    pub fn cancel_all_update_tasks(&self) {
        let tasks: Vec<scheduler::TaskId> = self.update_tasks.write().drain().map(|(_, t)| t).collect();
        for task in tasks {
            let _ = task.cancel();
        }
    }
}

/// Resolves which item wins each slot for `menu` based on lowest `priority` passing `view_requirement`.
///
/// Pure function so unit tests can validate priority resolution directly.
pub fn resolve_menu_items(
    menu: &GuiMenuConfig,
    ctx: &dyn RequirementContext,
) -> HashMap<u32, usize> {
    let mut best: HashMap<u32, (i32, usize)> = HashMap::new();
    for (idx, item) in menu.items.iter().enumerate() {
        if item.slots.is_empty() {
            continue;
        }
        if let Some(ref req) = item.view_requirement
            && !requirements::evaluate_block(req, ctx).passed
        {
            continue;
        }
        for &slot in &item.slots {
            if slot >= menu.size {
                continue;
            }
            let replace = match best.get(&slot) {
                None => true,
                Some(&(existing_prio, _)) => item.priority < existing_prio,
            };
            if replace {
                best.insert(slot, (item.priority, idx));
            }
        }
    }
    best.into_iter().map(|(slot, (_, idx))| (slot, idx)).collect()
}

/// Validates a command string before dispatching as console or player command.
/// Rejects control characters (including CR/LF command injection) and null bytes.
pub fn is_safe_command_line(cmd: &str) -> bool {
    let trimmed = cmd.trim();
    !trimmed.is_empty() && !trimmed.chars().any(|c| c.is_control() || c == '\0')
}

/// Sanitizes an untrusted user-supplied placeholder value (`%arg_N%`, `{named_arg}`,
/// `%player_name%`) when substituted inside a command action payload.
/// Strips control characters and rejects shell/command separators.
pub fn sanitize_command_arg(val: &str) -> String {
    val.chars()
        .filter(|c| !c.is_control() && *c != '\0' && *c != ';' && *c != '\n' && *c != '\r')
        .collect()
}

/// Returns `true` if a command string contains any argument/named-arg placeholder
/// that will be filled from player-supplied menu arguments.
fn is_command_action(kind: &actions::ActionKind) -> bool {
    matches!(
        kind,
        actions::ActionKind::Console
            | actions::ActionKind::Player
            | actions::ActionKind::CommandEvent
    )
}

/// Validates a player name token before interpolating into a console command.
fn is_safe_player_token(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'+')
}

/// Resolves built-in viewer/arg placeholders with command-safe sanitization for command lines,
/// then delegates to `soulshale.services`.
pub fn resolve_command_text_for_player(
    player: Uuid,
    player_name: &str,
    world_name: &str,
    args: &[String],
    named_args: &[String],
    raw: &str,
) -> Result<String> {
    let safe_name = sanitize_command_arg(player_name);
    let safe_world = sanitize_command_arg(world_name);
    let mut out = raw
        .replace("%player_name%", &safe_name)
        .replace("%player%", &safe_name)
        .replace("%player_uuid%", &format!("{:016x}{:016x}", player.hi, player.lo))
        .replace("%player_world%", &safe_world);

    for (i, val) in args.iter().enumerate() {
        let safe_val = sanitize_command_arg(val);
        out = out.replace(&format!("%arg_{}%", i + 1), &safe_val);
        if let Some(arg_name) = named_args.get(i) {
            out = out.replace(&format!("{{{arg_name}}}"), &safe_val);
            out = out.replace(&format!("%{arg_name}%"), &safe_val);
        }
    }

    let resolved = services::resolve_placeholders(Some(player), &out).unwrap_or(out);
    if !is_safe_command_line(&resolved) {
        return Err(Error::msg("rejected unsafe command line with control characters"));
    }
    // Reject obvious chained/newline injection from args or placeholders.
    Ok(resolved)
}

/// Resolves built-in viewer/arg placeholders, then delegates to `soulshale.services`.
pub fn resolve_text_for_player(
    player: Uuid,
    player_name: &str,
    world_name: &str,
    args: &[String],
    named_args: &[String],
    raw: &str,
) -> String {
    let mut out = raw
        .replace("%player_name%", player_name)
        .replace("%player%", player_name)
        .replace("%player_uuid%", &format!("{:016x}{:016x}", player.hi, player.lo))
        .replace("%player_world%", world_name);

    for (i, val) in args.iter().enumerate() {
        out = out.replace(&format!("%arg_{}%", i + 1), val);
        if let Some(arg_name) = named_args.get(i) {
            out = out.replace(&format!("{{{arg_name}}}"), val);
            out = out.replace(&format!("%{arg_name}%"), val);
        }
    }

    services::resolve_placeholders(Some(player), &out).unwrap_or(out)
}

/// Maps a soulshale `INVENTORY_CLICK` event into a DeluxeMenus [`ClickKind`].
#[must_use]
pub fn map_click_kind(click_type: u32, button: i32) -> ClickKind {
    match click_type {
        click::QUICK_MOVE => {
            if button == 1 {
                ClickKind::ShiftRight
            } else {
                ClickKind::ShiftLeft
            }
        }
        click::CLONE => ClickKind::Middle,
        _ => {
            if button == 1 {
                ClickKind::Right
            } else {
                ClickKind::Left
            }
        }
    }
}

/// Live [`RequirementContext`] backed by Soulshale host APIs + [`MenuState`].
struct LiveReqCtx<'a, 'c> {
    state: &'a MenuState,
    ctx: &'c Ctx<'c>,
    player: Uuid,
    player_name: String,
    world_name: String,
    args: Vec<String>,
    named_args: Vec<String>,
}

impl<'a, 'c> LiveReqCtx<'a, 'c> {
    fn new(
        state: &'a MenuState,
        ctx: &'c Ctx<'c>,
        player: Uuid,
        args: Vec<String>,
        named_args: Vec<String>,
    ) -> Self {
        let player_name = Player::new(player).name().unwrap_or_default();
        let world_name = Player::new(player)
            .info()
            .ok()
            .and_then(|info| world_folder_name(info.world))
            .unwrap_or_default();
        Self {
            state,
            ctx,
            player,
            player_name,
            world_name,
            args,
            named_args,
        }
    }
}

impl RequirementContext for LiveReqCtx<'_, '_> {
    fn resolve(&self, text: &str) -> String {
        resolve_text_for_player(
            self.player,
            &self.player_name,
            &self.world_name,
            &self.args,
            &self.named_args,
            text,
        )
    }

    fn has_permission(&self, permission: &str) -> bool {
        raw::commands::has_permission(self.player, permission).unwrap_or(false)
    }

    fn balance(&self) -> f64 {
        services::Economy::balance(self.player, "").unwrap_or(0.0)
    }

    fn exp(&self, level: bool) -> f64 {
        let p = self.ctx.player(self.player);
        if level {
            p.get(prop::PLAYER_XP_LEVEL)
                .ok()
                .and_then(value_to_f64)
                .unwrap_or(0.0)
        } else {
            p.get(prop::PLAYER_XP_TOTAL)
                .ok()
                .and_then(value_to_f64)
                .unwrap_or(0.0)
        }
    }

    fn inventory_items(&self) -> Vec<InventoryItemInfo> {
        let h = soulshale_plugin::abi::inventories::Holder {
            size: soulshale_plugin::abi::size_of::<soulshale_plugin::abi::inventories::Holder>(),
            kind: holder::ENTITY,
            entity: self.player,
            world: WorldHandle {
                index: 0,
                generation: 0,
            },
            pos: BlockPos { x: 0, y: 0, z: 0 },
            container: 0,
        };
        let mut out = Vec::new();
        let Ok(size) = raw::inventories::holder_size(self.ctx, &h) else {
            return out;
        };
        let count = size.min(41) as usize;
        let mut handles = vec![soulshale_plugin::abi::item_stack::EMPTY; count];
        if raw::inventories::slots(self.ctx, &h, 0, &mut handles).is_err() {
            return out;
        }
        for handle in handles {
            let stack = ItemStack::from_handle(handle);
            if stack.is_empty() {
                continue;
            }
            let Ok(key) = stack.kind() else {
                continue;
            };
            let Ok(material) = key.name() else {
                continue;
            };
            let amount = stack.count().unwrap_or(0);
            if amount == 0 {
                continue;
            }
            let name = stack.component("minecraft:custom_name").ok();
            let lore = stack
                .component("minecraft:lore")
                .ok()
                .map(|s| vec![s])
                .unwrap_or_default();
            out.push(InventoryItemInfo {
                material,
                amount,
                name,
                lore,
            });
        }
        out
    }

    fn meta(&self, key: &str) -> Option<MetaValue> {
        self.state.meta.read().get(self.player, key).cloned()
    }

    fn location(&self) -> Option<(String, f64, f64, f64)> {
        let loc = Player::new(self.player).position().ok()?;
        let world = world_folder_name(loc.world).unwrap_or_default();
        Some((world, loc.pos.x, loc.pos.y, loc.pos.z))
    }
}

/// Live [`ActionHost`] executing actions against Soulshale.
struct LiveActionHost<'a, 'c> {
    state: &'a Arc<MenuState>,
    ctx: &'c Ctx<'c>,
    player: Uuid,
    player_name: String,
    world_name: String,
    world_handle: Option<WorldHandle>,
    args: Vec<String>,
    named_args: Vec<String>,
    pending_refresh: bool,
    pending_close: bool,
    pending_open: Option<(String, Vec<String>)>,
    /// Set to `true` when a `[takemoney]`/`[givemoney]` call fails so subsequent actions abort.
    aborted: bool,
}

impl<'a, 'c> LiveActionHost<'a, 'c> {
    fn new(
        state: &'a Arc<MenuState>,
        ctx: &'c Ctx<'c>,
        player: Uuid,
        args: Vec<String>,
        named_args: Vec<String>,
    ) -> Self {
        let player_name = Player::new(player).name().unwrap_or_default();
        let world_handle = Player::new(player).info().ok().map(|i| i.world);
        let world_name = world_handle
            .and_then(world_folder_name)
            .unwrap_or_default();
        Self {
            state,
            ctx,
            player,
            player_name,
            world_name,
            world_handle,
            args,
            named_args,
            pending_refresh: false,
            pending_close: false,
            pending_open: None,
            aborted: false,
        }
    }
}

impl ActionHost for LiveActionHost<'_, '_> {
    fn resolve(&self, text: &str) -> String {
        resolve_text_for_player(
            self.player,
            &self.player_name,
            &self.world_name,
            &self.args,
            &self.named_args,
            text,
        )
    }

    fn run_player_command(&mut self, cmd: &str) {
        if self.aborted || !is_safe_command_line(cmd) {
            return;
        }
        if let Some(world) = self.world_handle {
            let sender = abi_cmd::Sender {
                size: soulshale_plugin::abi::size_of::<abi_cmd::Sender>(),
                kind: abi_cmd::sender::PLAYER,
                entity: self.player,
                world,
                pos: Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                answer: 0,
                typed: 0,
            };
            if raw::commands::run(self.ctx, world, &sender, cmd).is_err() {
                let cmd_owned = cmd.to_owned();
                let player = self.player;
                let _ = scheduler::run_on(Owner::of_entity(player), 0, move |c| {
                    if let Ok(info) = Player::new(player).info() {
                        let s = abi_cmd::Sender {
                            size: soulshale_plugin::abi::size_of::<abi_cmd::Sender>(),
                            kind: abi_cmd::sender::PLAYER,
                            entity: player,
                            world: info.world,
                            pos: Vec3 {
                                x: 0.0,
                                y: 0.0,
                                z: 0.0,
                            },
                            answer: 0,
                            typed: 0,
                        };
                        let _ = raw::commands::run(c, info.world, &s, &cmd_owned);
                    }
                    Ok(())
                });
            }
        }
    }

    fn run_console_command(&mut self, cmd: &str) {
        if self.aborted {
            return;
        }
        if !is_safe_command_line(cmd) {
            soulshale_plugin::warn!("menucraft blocked unsafe console command for {}", self.player_name);
            self.aborted = true;
            return;
        }
        if let Err(e) = soulshale_plugin::run_console(cmd) {
            soulshale_plugin::warn!("menucraft console command failed: {e}");
        }
    }

    fn run_command_event(&mut self, cmd: &str) {
        self.run_player_command(cmd);
    }

    fn send_legacy_message(&mut self, msg: &str) {
        let _ = Player::new(self.player).send(Text::legacy(msg));
    }

    fn broadcast_legacy_message(&mut self, msg: &str) {
        let text = Text::legacy(msg);
        if let Ok(players) = Player::online() {
            for p in players {
                let _ = p.send(text.clone());
            }
        }
    }

    fn send_minimessage(&mut self, msg: &str) {
        let _ = Player::new(self.player).send(Text::mini(msg));
    }

    fn broadcast_minimessage(&mut self, msg: &str) {
        let text = Text::mini(msg);
        if let Ok(players) = Player::online() {
            for p in players {
                let _ = p.send(text.clone());
            }
        }
    }

    fn send_json(&mut self, json: &str) {
        let _ = Player::new(self.player).send(Text::json(json));
    }

    fn play_sound(&mut self, sound_id: &str, volume: f32, pitch: f32) {
        let pos = Player::new(self.player)
            .position()
            .map(|p| p.pos)
            .unwrap_or(Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            });
        let _ = Player::new(self.player).sound(sound_id, sound_source::MASTER, pos, volume, pitch);
    }

    fn broadcast_sound(&mut self, sound_id: &str, volume: f32, pitch: f32) {
        if let Ok(players) = Player::online() {
            for p in players {
                let pos = p.position().map(|pos| pos.pos).unwrap_or(Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                });
                let _ = p.sound(sound_id, sound_source::MASTER, pos, volume, pitch);
            }
        }
    }

    fn close_menu(&mut self) {
        self.pending_close = true;
    }

    fn refresh_menu(&mut self) {
        self.pending_refresh = true;
    }

    fn open_menu(&mut self, menu_name: &str, args: Vec<String>) {
        self.pending_open = Some((menu_name.to_owned(), args));
    }

    fn give_money(&mut self, amount: f64) {
        if self.aborted || !amount.is_finite() || amount <= 0.0 {
            self.aborted = true;
            return;
        }
        match services::Economy::deposit(self.player, "", amount) {
            Ok(out) if out.is_done() => {}
            Ok(_) | Err(_) => {
                soulshale_plugin::warn!(
                    "menucraft Economy::deposit failed for {} ({amount}); aborting action chain",
                    self.player_name
                );
                self.aborted = true;
            }
        }
    }

    fn take_money(&mut self, amount: f64) {
        if self.aborted || !amount.is_finite() || amount <= 0.0 {
            self.aborted = true;
            return;
        }
        match services::Economy::withdraw(self.player, "", amount) {
            Ok(out) if out.is_done() => {}
            Ok(_) | Err(_) => {
                soulshale_plugin::warn!(
                    "menucraft Economy::withdraw failed for {} ({amount}); aborting action chain",
                    self.player_name
                );
                self.aborted = true;
            }
        }
    }

    fn give_exp(&mut self, amount: i64, levels: bool) {
        if self.aborted || !is_safe_player_token(&self.player_name) {
            return;
        }
        let amt = amount.max(0);
        if levels {
            let _ = soulshale_plugin::run_console(&format!(
                "xp add {} {amt} levels",
                self.player_name
            ));
        } else {
            let _ = soulshale_plugin::run_console(&format!(
                "xp add {} {amt} points",
                self.player_name
            ));
        }
    }

    fn take_exp(&mut self, amount: i64, levels: bool) {
        if self.aborted || !is_safe_player_token(&self.player_name) {
            return;
        }
        let amt = amount.max(0);
        if levels {
            let cur = self
                .ctx
                .player(self.player)
                .get(prop::PLAYER_XP_LEVEL)
                .ok()
                .and_then(value_to_f64)
                .unwrap_or(0.0) as i64;
            let next = (cur - amt).max(0);
            let _ = soulshale_plugin::run_console(&format!(
                "xp set {} {next} levels",
                self.player_name
            ));
        } else {
            let cur = self
                .ctx
                .player(self.player)
                .get(prop::PLAYER_XP_TOTAL)
                .ok()
                .and_then(value_to_f64)
                .unwrap_or(0.0) as i64;
            let next = (cur - amt).max(0);
            let _ = soulshale_plugin::run_console(&format!(
                "xp set {} {next} points",
                self.player_name
            ));
        }
    }

    fn meta_op(&mut self, op: &str, key: &str, meta_type: &str, value: &str) {
        let mut store = self.state.meta.write();
        match op.to_ascii_lowercase().as_str() {
            "set" => {
                if let Ok(mv) = MetaValue::parse(meta_type, value) {
                    store.set(self.player, key, mv);
                }
            }
            "add" => {
                if let Ok(delta) = value.trim().parse::<f64>() {
                    let _ = store.add(self.player, key, meta_type, delta);
                }
            }
            "subtract" | "sub" => {
                if let Ok(delta) = value.trim().parse::<f64>() {
                    let _ = store.add(self.player, key, meta_type, -delta);
                }
            }
            "remove" | "delete" => {
                store.remove(self.player, key);
            }
            _ => {}
        }
        drop(store);
        self.state.save_meta();
    }

    fn connect_server(&mut self, server: &str) {
        let _ = Player::new(self.player).transfer(server, 25565);
    }
}

/// Executes a slice of DeluxeMenus action strings (supporting `<delay>` and `<chance>`).
pub fn execute_action_list(
    state: &Arc<MenuState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    raw_actions: &[String],
    args: &[String],
    named_args: &[String],
) {
    let mut host = LiveActionHost::new(state, ctx, player, args.to_vec(), named_args.to_vec());
    for raw in raw_actions {
        let rewritten = rewrite_legacy_action_command(raw);
        let parsed = actions::parse_action(&rewritten);
        if !actions::passes_chance(parsed.chance) {
            continue;
        }
        if parsed.delay_ticks > 0 {
            let st = Arc::clone(state);
            let args_owned = args.to_vec();
            let named_owned = named_args.to_vec();
            let delay = parsed.delay_ticks;
            let _ = scheduler::run_on(Owner::of_entity(player), delay, move |delayed_ctx| {
                execute_single_delayed(&st, delayed_ctx, player, parsed, args_owned, named_owned);
                Ok(())
            });
        } else {
            if is_command_action(&parsed.kind) {
                let sanitized = resolve_command_text_for_player(
                    player,
                    &host.player_name,
                    &host.world_name,
                    args,
                    named_args,
                    &parsed.payload,
                );
                match sanitized {
                    Ok(cmd_payload) => {
                        let safe_parsed = ParsedAction {
                            kind: parsed.kind.clone(),
                            payload: cmd_payload,
                            delay_ticks: 0,
                            chance: None,
                        };
                        // Avoid double-resolving placeholders on already-sanitized command text.
                        let cmd = safe_parsed
                            .payload
                            .strip_prefix('/')
                            .unwrap_or(&safe_parsed.payload)
                            .trim();
                        if !cmd.is_empty() {
                            match safe_parsed.kind {
                                actions::ActionKind::Console => host.run_console_command(cmd),
                                actions::ActionKind::Player => host.run_player_command(cmd),
                                actions::ActionKind::CommandEvent => host.run_command_event(cmd),
                                _ => {}
                            }
                        }
                    }
                    Err(e) => {
                        soulshale_plugin::warn!("menucraft rejected unsafe command action: {e}");
                        host.aborted = true;
                    }
                }
            } else {
                actions::execute_parsed(&parsed, &mut host);
            }
            if host.aborted {
                break;
            }
        }
    }

    let pending_close = host.pending_close;
    let pending_refresh = host.pending_refresh;
    let pending_open = host.pending_open.take();
    drop(host);

    if pending_close {
        state.cancel_update_task(player);
        state.sessions.close(player);
        abi_support::menu::defer_close_menu(player);
    }
    if let Some((next_menu, next_args)) = pending_open {
        let st = Arc::clone(state);
        abi_support::menu::defer_on_player(player, move |pctx| {
            let _ = open_menu_for_player(&st, pctx, player, &next_menu, next_args);
            Ok(())
        });
    } else if pending_refresh {
        let st = Arc::clone(state);
        abi_support::menu::defer_on_player(player, move |pctx| {
            let _ = refresh_menu_for_player(&st, pctx, player);
            Ok(())
        });
    }
}

fn execute_single_delayed(
    state: &Arc<MenuState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    parsed: ParsedAction,
    args: Vec<String>,
    named_args: Vec<String>,
) {
    let mut host = LiveActionHost::new(state, ctx, player, args.clone(), named_args.clone());
    if is_command_action(&parsed.kind) {
        match resolve_command_text_for_player(
            player,
            &host.player_name,
            &host.world_name,
            &args,
            &named_args,
            &parsed.payload,
        ) {
            Ok(cmd_payload) => {
                let cmd = cmd_payload.strip_prefix('/').unwrap_or(&cmd_payload).trim();
                if !cmd.is_empty() {
                    match parsed.kind {
                        actions::ActionKind::Console => host.run_console_command(cmd),
                        actions::ActionKind::Player => host.run_player_command(cmd),
                        actions::ActionKind::CommandEvent => host.run_command_event(cmd),
                        _ => {}
                    }
                }
            }
            Err(e) => {
                soulshale_plugin::warn!("menucraft rejected delayed unsafe command action: {e}");
                host.aborted = true;
            }
        }
    } else {
        actions::execute_parsed(&parsed, &mut host);
    }
    let pending_close = host.pending_close;
    let pending_refresh = host.pending_refresh;
    let pending_open = host.pending_open.take();
    drop(host);

    if pending_close {
        state.cancel_update_task(player);
        state.sessions.close(player);
        abi_support::menu::defer_close_menu(player);
    }
    if let Some((next_menu, next_args)) = pending_open {
        let st = Arc::clone(state);
        abi_support::menu::defer_on_player(player, move |pctx| {
            let _ = open_menu_for_player(&st, pctx, player, &next_menu, next_args);
            Ok(())
        });
    } else if pending_refresh {
        let st = Arc::clone(state);
        abi_support::menu::defer_on_player(player, move |pctx| {
            let _ = refresh_menu_for_player(&st, pctx, player);
            Ok(())
        });
    }
}

/// Opens a configured DeluxeMenus GUI menu for `player` (checking `args` and `open_requirement`).
pub fn open_menu_for_player(
    state: &Arc<MenuState>,
    ctx: &Ctx<'_>,
    player: Uuid,
    menu_name: &str,
    args: Vec<String>,
) -> Result<bool> {
    let Some(menu) = state.registry.read().get(menu_name).cloned() else {
        return Ok(false);
    };

    if args.len() < menu.args.len() {
        if let Some(ref usage) = menu.args_usage_message {
            let _ = Player::new(player).send(Text::legacy(usage));
        }
        return Ok(false);
    }

    let req_ctx = LiveReqCtx::new(state, ctx, player, args.clone(), menu.args.clone());
    if let Some(ref open_req) = menu.open_requirement {
        let outcome = requirements::evaluate_block(open_req, &req_ctx);
        if !outcome.passed {
            execute_action_list(state, ctx, player, &outcome.actions, &args, &menu.args);
            return Ok(false);
        }
        if !outcome.actions.is_empty() {
            execute_action_list(state, ctx, player, &outcome.actions, &args, &menu.args);
        }
    }

    let slot_items = resolve_menu_items(&menu, &req_ctx);
    let title_resolved = req_ctx.resolve(&menu.menu_title);
    let rows = (menu.size / 9).clamp(1, 6);
    let menu_type = format!("minecraft:generic_9x{rows}");
    let mut built = Menu::chest(rows, Text::legacy(&title_resolved));

    for (&slot, &item_idx) in &slot_items {
        if let Some(item_cfg) = menu.items.get(item_idx)
            && let Some(stack) = build_item_stack(item_cfg, &|s| req_ctx.resolve(s))
        {
            built = built.set(slot, stack);
        }
    }

    state.cancel_update_task(player);
    let container_id = ctx.player(player).open(&built)?;
    let session_data = MenuSessionData {
        menu_id: menu.id.to_ascii_lowercase(),
        menu_size: menu.size,
        args: args.clone(),
        slot_items,
    };
    state
        .sessions
        .open(player, container_id, menu.id.clone(), menu_type, session_data);

    if !menu.open_commands.is_empty() {
        execute_action_list(state, ctx, player, &menu.open_commands, &args, &menu.args);
    }

    let has_updatable = menu.items.iter().any(|i| i.update);
    if menu.update_interval > 0 && has_updatable {
        let period_ticks = menu.update_interval.saturating_mul(20).max(20);
        let st = Arc::clone(state);
        if let Ok(task_id) = scheduler::every(
            Owner::of_entity(player),
            period_ticks,
            period_ticks,
            move |tick_ctx| {
                if !st.sessions.is_open(player) {
                    st.cancel_update_task(player);
                    return Ok(());
                }
                let _ = refresh_menu_for_player(&st, tick_ctx, player);
                Ok(())
            },
        ) {
            state
                .update_tasks
                .write()
                .insert(PlayerKey::from(player), task_id);
        }
    }

    Ok(true)
}

/// Refreshes items in the player's currently open DeluxeMenus session.
pub fn refresh_menu_for_player(
    state: &Arc<MenuState>,
    ctx: &Ctx<'_>,
    player: Uuid,
) -> Result<()> {
    let Some(session) = state.sessions.get_cloned(player) else {
        return Ok(());
    };
    let Some(menu) = state.registry.read().get(&session.data.menu_id).cloned() else {
        return Ok(());
    };

    let req_ctx = LiveReqCtx::new(
        state,
        ctx,
        player,
        session.data.args.clone(),
        menu.args.clone(),
    );
    let slot_items = resolve_menu_items(&menu, &req_ctx);
    let empty_air = ItemStack::of("minecraft:air", 1).ok();
    for slot in 0..menu.size {
        if let Some(&item_idx) = slot_items.get(&slot) {
            if let Some(item_cfg) = menu.items.get(item_idx)
                && let Some(stack) = build_item_stack(item_cfg, &|s| req_ctx.resolve(s))
            {
                let _ = ctx.player(player).set_menu_slot(slot, &stack);
            }
        } else if let Some(ref air) = empty_air {
            let _ = ctx.player(player).set_menu_slot(slot, air);
        }
    }

    state.sessions.with_session_mut(player, |s| {
        s.data.slot_items = slot_items;
    });
    Ok(())
}

/// Subscribes to inventory click, drag, close, and player leave events.
pub fn register_events(load: &mut Load<crate::MenuCraft, Concurrent>) -> Result<()> {
    load.on::<event::InventoryClick>().handle(|plugin, ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if !plugin.state.sessions.matches_menu_type(player, e.menu_type()) {
            return Ok(());
        }
        let Some(session) = plugin.state.sessions.get_cloned(player) else {
            return Ok(());
        };
        LockedSlots::top(session.data.menu_size).guard_click(e);
        if e.slot() < 0 || (e.slot() as u32) >= session.data.menu_size {
            return Ok(());
        }
        let slot = e.slot() as u32;
        let Some(&item_idx) = session.data.slot_items.get(&slot) else {
            return Ok(());
        };
        let Some(menu) = plugin.state.registry.read().get(&session.data.menu_id).cloned() else {
            return Ok(());
        };
        let Some(item_cfg) = menu.items.get(item_idx) else {
            return Ok(());
        };

        let click_kind = map_click_kind(e.click(), e.button());
        let req_ctx = LiveReqCtx::new(
            &plugin.state,
            ctx,
            player,
            session.data.args.clone(),
            menu.args.clone(),
        );

        if let Some(req_block) = item_cfg.requirement_for(click_kind) {
            let outcome = requirements::evaluate_block(req_block, &req_ctx);
            if !outcome.passed {
                execute_action_list(
                    &plugin.state,
                    ctx,
                    player,
                    &outcome.actions,
                    &session.data.args,
                    &menu.args,
                );
                return Ok(());
            }
            if !outcome.actions.is_empty() {
                execute_action_list(
                    &plugin.state,
                    ctx,
                    player,
                    &outcome.actions,
                    &session.data.args,
                    &menu.args,
                );
            }
        }

        let cmds: Vec<String> = item_cfg
            .commands_for(click_kind)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if !cmds.is_empty() {
            execute_action_list(
                &plugin.state,
                ctx,
                player,
                &cmds,
                &session.data.args,
                &menu.args,
            );
        }
        Ok(())
    })?;

    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, e| {
        if e.flags() & menu_flag::PLUGIN == 0 {
            return Ok(());
        }
        let player = e.player();
        if let Some(session) = plugin.state.sessions.get_cloned(player)
            && session.menu_type == e.menu_type()
        {
            LockedSlots::top(session.data.menu_size).guard_drag(e);
        }
        Ok(())
    })?;

    load.on::<event::InventoryClose>()
        .skip_own()
        .handle(|plugin, ctx, e| {
        let player = e.player();
        if let Some(closed) = plugin.state.sessions.close_if_container(player, e.container()) {
            plugin.state.cancel_update_task(player);
            if let Some(menu) = plugin.state.registry.read().get(&closed.data.menu_id).cloned()
                && !menu.close_commands.is_empty()
            {
                execute_action_list(
                    &plugin.state,
                    ctx,
                    player,
                    &menu.close_commands,
                    &closed.data.args,
                    &menu.args,
                );
            }
        }
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, e| {
        let player = e.player();
        plugin.state.cancel_update_task(player);
        plugin.state.sessions.close(player);
        Ok(())
    })?;

    Ok(())
}

/// Rewrites legacy Java plugin command prefixes inside `[player]`/`[console]` actions
/// to their standardized Soulshale equivalents, preserving leading/inline `<delay=...>` and
/// `<chance=...>` modifiers cleanly.
#[must_use]
pub fn rewrite_legacy_action_command(raw: &str) -> String {
    let trimmed = raw.trim();
    for tag in ["[player]", "[console]", "[commandevent]"] {
        if let Some(rest) = trimmed
            .get(..tag.len())
            .filter(|p| p.eq_ignore_ascii_case(tag))
            .map(|_| &trimmed[tag.len()..])
        {
            let body = rest.trim_start();
            let (body_no_slash, suffixes) = split_command_and_modifiers(body);
            let mapped = rewrite_command_body(tag, body_no_slash);
            if let Some(new_body) = mapped {
                if suffixes.is_empty() {
                    return format!("{tag} {new_body}");
                }
                return format!("{tag} {new_body}{suffixes}");
            }
            return raw.to_owned();
        }
    }
    raw.to_owned()
}

fn split_command_and_modifiers(body: &str) -> (&str, String) {
    let mut base = body.strip_prefix('/').unwrap_or(body);
    let mut mods = String::new();
    while let Some(idx) = base.rfind('<') {
        let tail = base[idx..].trim();
        let lower = tail.to_ascii_lowercase();
        if (lower.starts_with("<delay=") || lower.starts_with("<chance=")) && lower.ends_with('>') {
            mods.insert_str(0, tail);
            base = base[..idx].trim_end();
        } else {
            break;
        }
    }
    (base.trim(), mods)
}

fn rewrite_command_body(tag: &str, body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let is_console = tag.eq_ignore_ascii_case("[console]");

    // Strip legacy `chatcolor2:` namespace prefix first.
    if lower.starts_with("chatcolor2:") {
        let after = &body["chatcolor2:".len()..];
        let after_l = after.to_ascii_lowercase();
        if after_l == "chatcolor" || after_l == "chatcolor gui" || after_l == "chatcolor menu" {
            return Some("chatcolor gui".to_owned());
        }
        if let Some(rest) = after.strip_prefix("chatcolor ").or_else(|| after.strip_prefix("CHATCOLOR ")) {
            let trimmed = rest.trim();
            if trimmed.eq_ignore_ascii_case("clear")
                || trimmed.eq_ignore_ascii_case("gui")
                || trimmed.eq_ignore_ascii_case("menu")
            {
                return Some(format!("chatcolor {trimmed}"));
            }
            // Legacy `chatcolor2:chatcolor %player_name% %preset-name` -> `chatcolor custom <preset-name>`
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 2 && let Some(preset) = parts[1].strip_prefix('%') {
                return Some(format!("chatcolor custom {preset}"));
            }
        }
        return Some(after.to_owned());
    }

    // Legacy CMI & LuckPerms prefixes.
    if let Some(after) = strip_prefix_ci(body, "cmi ") {
        if let Some(money_rest) = strip_prefix_ci(after, "money ") {
            return Some(format!("eco {money_rest}"));
        }
        return Some(format!("as {after}"));
    }
    if lower == "cmi" {
        return Some("as".to_owned());
    }
    if let Some(after) = strip_prefix_ci(body, "lp ") {
        return Some(format!("pc {after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "luckperms ") {
        return Some(format!("pc {after}"));
    }

    // Legacy TAB namespaced command -> `/sb` (scoreboard toggle) or `/tlp`.
    if let Some(after) = strip_prefix_ci(body, "tab:tab ") {
        if after.eq_ignore_ascii_case("scoreboard") || strip_prefix_ci(after, "scoreboard ").is_some() {
            return Some("sb toggle".to_owned());
        }
        return Some(format!("tlp {after}"));
    }
    if lower == "tab:tab" {
        return Some("tlp".to_owned());
    }

    // Dedicated Soulshale menu/plugin commands referenced by live DeluxeMenus YAML.
    if let Some(after) = strip_prefix_ci(body, "fancyglow")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("gfx{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "glow_color")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("gfx color{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "glow_custom")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("gfx gui{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "chatcolor_custom_aesthetic")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("mc open ChatColor-Aesthetic{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "chatcolor_custom_environmental")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("mc open ChatColor-Environmental{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "chatcolor_custom_glitch")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("mc open ChatColor-Glitch{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "chatcolor_custom")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("mc open ChatColor-CustomMenu{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "chatcolor_color")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("mc open ChatColor-Minecraft{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "axplayerwarps")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("pw{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "mcmmogui")
        && (after.is_empty() || after.starts_with(' '))
    {
        return Some(format!("skills{after}"));
    }
    if let Some(after) = strip_prefix_ci(body, "money ") {
        return Some(format!("eco {after}"));
    }
    if is_console {
        if let Some(after) = strip_prefix_ci(body, "exp give ") {
            return Some(format!("xp add {after} points"));
        }
        if let Some(after) = strip_prefix_ci(body, "tokens ") {
            return Some(format!("points {after}"));
        }
    }

    None
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn world_folder_name(handle: WorldHandle) -> Option<String> {
    let mut name = None;
    let _ = World(handle).info(|info| {
        // SAFETY: host string is valid for the duration of the `info` callback.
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

fn value_to_f64(v: Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(i as f64),
        Value::Float(f) => Some(f),
        Value::Bool(b) => Some(if b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::parse_menu_yaml;
    use std::collections::HashSet;

    struct TestReqCtx {
        perms: HashSet<String>,
    }

    impl RequirementContext for TestReqCtx {
        fn resolve(&self, text: &str) -> String {
            text.to_owned()
        }
        fn has_permission(&self, permission: &str) -> bool {
            self.perms.contains(permission)
        }
        fn balance(&self) -> f64 {
            0.0
        }
        fn exp(&self, _level: bool) -> f64 {
            0.0
        }
        fn inventory_items(&self) -> Vec<InventoryItemInfo> {
            Vec::new()
        }
        fn meta(&self, _key: &str) -> Option<MetaValue> {
            None
        }
        fn location(&self) -> Option<(String, f64, f64, f64)> {
            None
        }
    }

    #[test]
    fn priority_resolution_picks_lowest_passing_priority() {
        let yaml = r#"
menu_title: 'Priority Test'
size: 9
items:
  fallback:
    material: STONE
    slot: 4
    priority: 3
  vip:
    material: GOLD_BLOCK
    slot: 4
    priority: 2
    view_requirement:
      requirements:
        p:
          type: has permission
          permission: menu.vip
  admin:
    material: DIAMOND_BLOCK
    slot: 4
    priority: 1
    view_requirement:
      requirements:
        p:
          type: has permission
          permission: menu.admin
"#;
        let menu = parse_menu_yaml("prio", "prio.yml", yaml).expect("parse ok");
        let empty = TestReqCtx {
            perms: HashSet::new(),
        };
        assert_eq!(resolve_menu_items(&menu, &empty).get(&4), Some(&0));

        let mut vip = HashSet::new();
        vip.insert("menu.vip".into());
        assert_eq!(
            resolve_menu_items(&menu, &TestReqCtx { perms: vip }).get(&4),
            Some(&1)
        );

        let mut admin = HashSet::new();
        admin.insert("menu.vip".into());
        admin.insert("menu.admin".into());
        assert_eq!(
            resolve_menu_items(&menu, &TestReqCtx { perms: admin }).get(&4),
            Some(&2)
        );
    }

    #[test]
    fn click_kind_mapping_matches_vanilla_ids() {
        assert_eq!(map_click_kind(click::PICKUP, 0), ClickKind::Left);
        assert_eq!(map_click_kind(click::PICKUP, 1), ClickKind::Right);
        assert_eq!(map_click_kind(click::QUICK_MOVE, 0), ClickKind::ShiftLeft);
        assert_eq!(map_click_kind(click::QUICK_MOVE, 1), ClickKind::ShiftRight);
        assert_eq!(map_click_kind(click::CLONE, 2), ClickKind::Middle);
    }

    #[test]
    fn rewrites_legacy_deluxemenus_commands_and_preserves_modifiers() {
        assert_eq!(
            rewrite_legacy_action_command("[player] chatcolor_custom_aesthetic<delay=20>"),
            "[player] mc open ChatColor-Aesthetic<delay=20>"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] chatcolor_color<delay=20>"),
            "[player] mc open ChatColor-Minecraft<delay=20>"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] chatcolor_custom"),
            "[player] mc open ChatColor-CustomMenu"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] chatcolor2:chatcolor %player_name% %vaporwave-aesthetic"),
            "[player] chatcolor custom vaporwave-aesthetic"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] chatcolor2:chatcolor gui"),
            "[player] chatcolor gui"
        );
        assert_eq!(
            rewrite_legacy_action_command("[console] cmi money give Steve 3000"),
            "[console] eco give Steve 3000"
        );
        assert_eq!(
            rewrite_legacy_action_command("[console] lp user Steve permission set foo true"),
            "[console] pc user Steve permission set foo true"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] tab:tab scoreboard"),
            "[player] sb toggle"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] fancyglow disable"),
            "[player] gfx disable"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] axplayerwarps"),
            "[player] pw"
        );
        assert_eq!(
            rewrite_legacy_action_command("[player] mcmmogui"),
            "[player] skills"
        );
        assert_eq!(
            rewrite_legacy_action_command("[console] exp give Steve 100"),
            "[console] xp add Steve 100 points"
        );
        assert_eq!(
            rewrite_legacy_action_command("[console] tokens give Steve 1"),
            "[console] points give Steve 1"
        );
        assert_eq!(
            rewrite_legacy_action_command("[console] money give Steve 500"),
            "[console] eco give Steve 500"
        );
    }

    #[test]
    fn command_injection_sanitization_blocks_control_chars_and_separators() {
        assert!(is_safe_command_line("give Steve diamond 1"));
        assert!(!is_safe_command_line(""));
        assert!(!is_safe_command_line("give Steve diamond 1\nop Evil"));
        assert!(!is_safe_command_line("say hi\r\nstop"));
        assert!(!is_safe_command_line("say hi\0stop"));
        assert_eq!(sanitize_command_arg("foo\nop Evil;rm"), "fooop Evilrm");
        assert!(is_safe_player_token("Steve_123"));
        assert!(is_safe_player_token("+Betu_Sama"));
        assert!(!is_safe_player_token("Steve\nop"));
        assert!(!is_safe_player_token("Steve;op"));
    }
}
