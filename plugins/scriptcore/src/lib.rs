//! `scriptcore` — Sandboxed, hot-reloadable native Rust Rhai scripting host plugin
//! inspired by `Skript` and its addons with zero JVM overhead.
//!
//! Features:
//! - Script discovery in `data_dir()/scripts/*.rhai` (files prefixed with `-` are disabled).
//! - Compiled `rhai::AST` caching with strict sandboxing (`max_operations = 250_000`,
//!   `max_expr_depths = (64, 32)`, `max_call_levels = 32`) and per-script error isolation.
//! - Persistent key-value storage in SQLite WAL (`data_dir()/variables.db`).
//! - Event hooks (`join`, `quit`, `chat`, `block_break`, `block_place`, `interact`,
//!   `interact_entity`, `damage`, `death`, `respawn`, `move`, `sneak`, `command`, `tick`),
//!   dynamic command interception via `register_command`, and periodic `every_ticks` timers.
//! - Admin commands: `/scriptcore` (`/sc`, `/rs`) with `list`, `reload`, `enable`, `disable`,
//!   `info`, `vars`, `varset`, `vardel`, `status`, `version`.

pub mod cache;
pub mod commands;
pub mod convert;
pub mod host;
pub mod manager;
pub mod storage;
pub mod util;

use std::path::PathBuf;
use std::sync::Arc;

use abi_support::i18n::I18n;
use parking_lot::Mutex;
use rhai::Dynamic;
use soulshale_abi::events::{click as click_kind, menu_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::scheduler::TaskId;
use soulshale_plugin::{Concurrent, Load, LockedSlots, scheduler};

use crate::cache::ScriptRuntimeCache;
use crate::host::{
    SoulshaleHostBridge, event_map, format_uuid, refresh_player_cache, resolve_world_name,
    schedule_refresh_player_cache,
};
use crate::manager::ScriptManager;
use crate::storage::VarStore;
use crate::util::translate_color;

const EN_YML: &str = include_str!("../lang/en.yml");
const VI_YML: &str = include_str!("../lang/vi.yml");

/// Plugin identifier matching `plugin.toml`.
pub const PLUGIN_ID: &str = "scriptcore";

/// Main concurrent plugin handle for `scriptcore`.
#[derive(Debug)]
pub struct ScriptCore {
    /// Core script manager owning compiled ASTs, event/command/timer registries, and SQLite vars.
    pub manager: Arc<ScriptManager>,
    /// Shared live runtime cache (player items/state + open script Chest GUIs).
    pub cache: Arc<ScriptRuntimeCache>,
    /// Localized message catalog.
    pub i18n: Arc<I18n>,
    /// Periodic 1-tick scheduler driving `every_ticks` and `tick` event handlers.
    tick_task: Mutex<Option<TaskId>>,
}

impl ConcurrentPlugin for ScriptCore {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let data_dir =
            soulshale_plugin::data_dir().unwrap_or_else(|_| PathBuf::from("plugins/scriptcore"));
        let i18n = Arc::new(I18n::load(&data_dir, "vi", &[("en", EN_YML), ("vi", VI_YML)]));
        let vars = Arc::new(
            VarStore::open(&data_dir.join("variables.db"))
                .map_err(|e| Error::msg(format!("{PLUGIN_ID}: {e}")))?,
        );
        let cache = Arc::new(ScriptRuntimeCache::new());
        let host = Arc::new(SoulshaleHostBridge::new(Arc::clone(&cache)));
        let manager = Arc::new(
            ScriptManager::new(data_dir, host, vars)
                .map_err(|e| Error::msg(format!("{PLUGIN_ID}: {e}")))?,
        );

        commands::register_permissions(load)?;
        commands::register_commands(load)?;
        register_events(load)?;

        Ok(Self {
            manager,
            cache,
            i18n,
            tick_task: Mutex::new(None),
        })
    }

    fn enable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        abi_support::perms::register_perm_meta("scriptcore.admin", "Quản trị script (list/enable/disable/info/vars)", "Administer scripts and variables", "/sc", 2);
        abi_support::perms::register_perm_meta("scriptcore.reload", "Tải lại toàn bộ script ScriptCore", "Reload all ScriptCore scripts", "/sc", 2);
        let report = self.manager.reload_all();
        for (name, err) in &report.errors {
            soulshale_plugin::warn!("{PLUGIN_ID}: failed to load '{name}': {err}");
        }

        let mgr_for_tick = Arc::clone(&self.manager);
        let task_id = scheduler::every(Owner::Global, 1, 1, move |_ctx| {
            mgr_for_tick.on_server_tick();
            Ok(())
        })?;
        *self.tick_task.lock() = Some(task_id);

        let ms = report.elapsed_us as f64 / 1000.0;
        soulshale_plugin::info!(
            "{PLUGIN_ID} v{} enabled in {ms:.2}ms ({} active, {} disabled, {} errors, {} vars)",
            env!("CARGO_PKG_VERSION"),
            report.active,
            report.disabled,
            report.errors.len(),
            self.manager.vars().count(),
        );
        Ok(())
    }

    fn disable(&self, _ctx: &Ctx<'_>) -> Result<()> {
        if let Some(task_id) = self.tick_task.lock().take() {
            let _ = task_id.cancel();
        }
        soulshale_plugin::info!("{PLUGIN_ID} disabled cleanly");
        Ok(())
    }
}

fn register_events(load: &mut Load<ScriptCore, Concurrent>) -> Result<()> {
    load.on::<event::PlayerJoin>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            let uuid = e.player();
            refresh_player_cache(&plugin.cache, ctx, uuid);
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(uuid))),
                ("name", Dynamic::from(e.name().to_owned())),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
            ]);
            plugin.manager.dispatch_event("join", payload);
            Ok(())
        })?;

    load.on::<event::PlayerLeave>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, e| {
            let uuid = e.player();
            let uuid_str = format_uuid(uuid);
            plugin.cache.remove_player(uuid, &uuid_str);
            let payload = event_map([
                ("player", Dynamic::from(uuid_str)),
                ("name", Dynamic::from(e.name().to_owned())),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
            ]);
            plugin.manager.dispatch_event("quit", payload);
            Ok(())
        })?;

    load.on::<event::PlayerChat>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("chat") {
                return Ok(());
            }
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(e.player()))),
                ("name", Dynamic::from(e.name().to_owned())),
                ("message", Dynamic::from(e.text().to_owned())),
            ]);
            if plugin.manager.dispatch_event("chat", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerCommand>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            let raw_line = e.text().trim();
            let sender_uuid = format_uuid(e.player());
            let mut parts = raw_line.split_whitespace();
            let cmd_name = parts.next().unwrap_or("");
            let args: Vec<String> = parts.map(str::to_owned).collect();

            // First check registered script commands (exact command interception like Skript).
            if !cmd_name.is_empty()
                && let Some(outcome) =
                    plugin
                        .manager
                        .dispatch_command(cmd_name, &sender_uuid, args.clone())
            {
                e.cancel();
                match outcome {
                    Ok(val) => {
                        if let Ok(s) = val.into_string()
                            && !s.is_empty()
                        {
                            let _ = Player::new(e.player()).send(Text::legacy(&translate_color(&s)));
                        }
                    }
                    Err(err) => {
                        let _ = Player::new(e.player())
                            .send(Text::legacy(&translate_color(&format!("&c{err}"))));
                    }
                }
                return Ok(());
            }

            let payload = event_map([
                ("player", Dynamic::from(sender_uuid)),
                ("name", Dynamic::from(e.name().to_owned())),
                ("command", Dynamic::from(raw_line.to_owned())),
                ("label", Dynamic::from(cmd_name.to_owned())),
                (
                    "args",
                    Dynamic::from_array(args.into_iter().map(Dynamic::from).collect()),
                ),
            ]);
            if plugin.manager.dispatch_event("command", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockBreak>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("block_break") {
                return Ok(());
            }
            let uuid = e.player();
            refresh_player_cache(&plugin.cache, ctx, uuid);
            let pos = e.pos();
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(uuid))),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
                ("x", Dynamic::from(i64::from(pos.x))),
                ("y", Dynamic::from(i64::from(pos.y))),
                ("z", Dynamic::from(i64::from(pos.z))),
            ]);
            if plugin.manager.dispatch_event("block_break", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("block_place") {
                return Ok(());
            }
            let uuid = e.player();
            refresh_player_cache(&plugin.cache, ctx, uuid);
            let pos = e.pos();
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(uuid))),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
                ("x", Dynamic::from(i64::from(pos.x))),
                ("y", Dynamic::from(i64::from(pos.y))),
                ("z", Dynamic::from(i64::from(pos.z))),
            ]);
            if plugin.manager.dispatch_event("block_place", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteract>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("interact") {
                return Ok(());
            }
            let uuid = e.player();
            refresh_player_cache(&plugin.cache, ctx, uuid);
            let pos = e.pos();
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(uuid))),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
                ("action", Dynamic::from(i64::from(e.action()))),
                ("hand", Dynamic::from(i64::from(e.hand()))),
                ("x", Dynamic::from(i64::from(pos.x))),
                ("y", Dynamic::from(i64::from(pos.y))),
                ("z", Dynamic::from(i64::from(pos.z))),
            ]);
            if plugin.manager.dispatch_event("interact", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("interact_entity") {
                return Ok(());
            }
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(e.player()))),
                ("entity", Dynamic::from(format_uuid(e.entity()))),
                ("hand", Dynamic::from(i64::from(e.hand()))),
            ]);
            if plugin.manager.dispatch_event("interact_entity", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::EntityDamage>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("damage") {
                return Ok(());
            }
            let entity = e.entity();
            let attacker = e.attacker();
            refresh_player_cache(&plugin.cache, ctx, entity);
            if attacker.to_u128() != 0 {
                schedule_refresh_player_cache(&plugin.cache, attacker);
            }
            let payload = event_map([
                ("entity", Dynamic::from(format_uuid(entity))),
                ("attacker", Dynamic::from(format_uuid(attacker))),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
                ("amount", Dynamic::from(f64::from(e.amount()))),
            ]);
            if plugin.manager.dispatch_event("damage", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("death") {
                return Ok(());
            }
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(e.player()))),
                ("killer", Dynamic::from(format_uuid(e.killer()))),
                ("world", Dynamic::from(resolve_world_name(e.world()))),
            ]);
            plugin.manager.dispatch_event("death", payload);
            Ok(())
        })?;

    load.on::<event::PlayerRespawn>()
        .priority(Priority::NORMAL)
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("respawn") {
                return Ok(());
            }
            let to = e.to();
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(e.player()))),
                ("world", Dynamic::from(resolve_world_name(to.world))),
                ("x", Dynamic::from(to.pos.x)),
                ("y", Dynamic::from(to.pos.y)),
                ("z", Dynamic::from(to.pos.z)),
            ]);
            plugin.manager.dispatch_event("respawn", payload);
            Ok(())
        })?;

    load.on::<event::PlayerMove>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("move") {
                return Ok(());
            }
            let to = e.to();
            let from = e.from();
            let payload = event_map([
                ("player", Dynamic::from(format_uuid(e.player()))),
                ("world", Dynamic::from(resolve_world_name(to.world))),
                ("from_x", Dynamic::from(from.pos.x)),
                ("from_y", Dynamic::from(from.pos.y)),
                ("from_z", Dynamic::from(from.pos.z)),
                ("x", Dynamic::from(to.pos.x)),
                ("y", Dynamic::from(to.pos.y)),
                ("z", Dynamic::from(to.pos.z)),
            ]);
            if plugin.manager.dispatch_event("move", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerToggleSneak>()
        .priority(Priority::NORMAL)
        .handle(|plugin, ctx, e| {
            let uuid = e.player();
            let uuid_str = format_uuid(uuid);
            plugin.cache.set_sneaking(&uuid_str, e.on());
            refresh_player_cache(&plugin.cache, ctx, uuid);
            let payload = event_map([
                ("player", Dynamic::from(uuid_str)),
                ("sneaking", Dynamic::from(e.on())),
            ]);
            plugin.manager.dispatch_event("sneak", payload);
            Ok(())
        })?;

    load.on::<event::EntitySpawn>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .skip_own()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("entity_spawn") {
                return Ok(());
            }
            let at = e.at();
            let entity_type = soulshale_plugin::Key::from_raw(e.kind())
                .name()
                .unwrap_or_default();
            let payload = event_map([
                ("entity", Dynamic::from(format_uuid(e.entity()))),
                ("type", Dynamic::from(entity_type)),
                ("world", Dynamic::from(resolve_world_name(at.world))),
                ("x", Dynamic::from(at.pos.x)),
                ("y", Dynamic::from(at.pos.y)),
                ("z", Dynamic::from(at.pos.z)),
            ]);
            if plugin.manager.dispatch_event("entity_spawn", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::InventoryClick>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            let player = e.player();
            let uuid_str = format_uuid(player);
            if e.flags() & menu_flag::PLUGIN != 0
                && let Some(session) = plugin.cache.guis.get_cloned(player)
                && session.menu_type == e.menu_type()
            {
                let locked = LockedSlots::top(session.data.top_size);
                locked.guard_click(e);
                let slot = e.slot();
                if slot >= 0 && (slot as u32) < session.data.top_size {
                    e.cancel();
                    let is_shift = e.click() == click_kind::QUICK_MOVE;
                    let button = i64::from(e.button());
                    let outcome = plugin.manager.invoke_function(
                        &session.data.click_fn,
                        vec![
                            Dynamic::from(uuid_str.clone()),
                            Dynamic::from(i64::from(slot)),
                            Dynamic::from(button),
                            Dynamic::from(is_shift),
                        ],
                    );
                    if let Some(val) = outcome
                        && val
                            .into_string()
                            .is_ok_and(|s| s.eq_ignore_ascii_case("close"))
                    {
                        plugin.cache.guis.close(player);
                        plugin.cache.gui_by_uuid.remove(&uuid_str);
                        abi_support::menu::defer_close_menu(player);
                    }
                }
            } else if plugin.manager.has_event_listeners("inventory_click") {
                let item_id = e.item().kind().and_then(Key::name).unwrap_or_default();
                let cursor_id = e.cursor().kind().and_then(Key::name).unwrap_or_default();
                let payload = event_map([
                    ("player", Dynamic::from(uuid_str.clone())),
                    ("uuid", Dynamic::from(uuid_str)),
                    ("menu_type", Dynamic::from(e.menu_type().to_owned())),
                    ("slot", Dynamic::from(i64::from(e.slot()))),
                    ("button", Dynamic::from(i64::from(e.button()))),
                    ("is_shift", Dynamic::from(e.click() == click_kind::QUICK_MOVE)),
                    ("item", Dynamic::from(item_id)),
                    ("cursor", Dynamic::from(cursor_id)),
                ]);
                if plugin.manager.dispatch_event("inventory_click", payload) {
                    e.cancel();
                }
            }
            refresh_player_cache(&plugin.cache, ctx, player);
            Ok(())
        })?;

    load.on::<event::PlayerToggleFlight>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("toggle_flight") {
                return Ok(());
            }
            let player = e.player();
            refresh_player_cache(&plugin.cache, ctx, player);
            let id = format_uuid(player);
            let payload = event_map([
                ("player", Dynamic::from(id.clone())),
                ("uuid", Dynamic::from(id)),
                ("on", Dynamic::from(e.on())),
                ("flying", Dynamic::from(e.on())),
            ]);
            if plugin.manager.dispatch_event("toggle_flight", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerFish>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, ctx, e| {
            if !plugin.manager.has_event_listeners("fish") {
                return Ok(());
            }
            let player = e.player();
            refresh_player_cache(&plugin.cache, ctx, player);
            let id = format_uuid(player);
            let payload = event_map([
                ("player", Dynamic::from(id.clone())),
                ("uuid", Dynamic::from(id)),
                ("state", Dynamic::from(i64::from(e.state()))),
                ("hook", Dynamic::from(format_uuid(e.hook()))),
                ("caught", Dynamic::from(format_uuid(e.caught()))),
                ("experience", Dynamic::from(i64::from(e.experience()))),
            ]);
            if plugin.manager.dispatch_event("fish", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::ProjectileLaunch>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("projectile_launch") {
                return Ok(());
            }
            let kind = Key::from_raw(e.kind()).name().unwrap_or_default();
            let payload = event_map([
                ("projectile", Dynamic::from(format_uuid(e.projectile()))),
                ("kind", Dynamic::from(kind)),
                ("shooter", Dynamic::from(format_uuid(e.shooter()))),
            ]);
            if plugin.manager.dispatch_event("projectile_launch", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::ProjectileHit>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if !plugin.manager.has_event_listeners("projectile_hit") {
                return Ok(());
            }
            let bp = e.pos();
            let payload = event_map([
                ("projectile", Dynamic::from(format_uuid(e.projectile()))),
                ("shooter", Dynamic::from(format_uuid(e.shooter()))),
                ("entity", Dynamic::from(format_uuid(e.entity()))),
                ("x", Dynamic::from(i64::from(bp.x))),
                ("y", Dynamic::from(i64::from(bp.y))),
                ("z", Dynamic::from(i64::from(bp.z))),
                ("face", Dynamic::from(i64::from(e.face()))),
            ]);
            if plugin.manager.dispatch_event("projectile_hit", payload) {
                e.cancel();
            }
            Ok(())
        })?;

    load.on::<event::InventoryDrag>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, e| {
            if e.flags() & menu_flag::PLUGIN != 0
                && let Some(session) = plugin.cache.guis.get_cloned(e.player())
                && session.menu_type == e.menu_type()
            {
                LockedSlots::top(session.data.top_size).guard_drag(e);
            }
            Ok(())
        })?;

    load.on::<event::InventoryClose>()
        .priority(Priority::NORMAL)
        .skip_own()
        .handle(|plugin, _ctx, e| {
            let player = e.player();
            if plugin
                .cache
                .guis
                .close_if_container(player, e.container())
                .is_some()
            {
                plugin.cache.gui_by_uuid.remove(&format_uuid(player));
            }
            Ok(())
        })?;

    Ok(())
}

soulshale_plugin::export_plugin!(concurrent ScriptCore);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;

    use crate::cache::ArmorSnapshot;
    use crate::host::{
        EntitySnapshot, HostBridge, ItemSnapshot, ItemSpec, PosSnapshot, TargetBlockSnapshot,
    };
    use crate::manager::ScriptStatus;
    use crate::util::{read_sandboxed_file, strip_color, write_sandboxed_file};

    #[derive(Debug, Default)]
    struct MockHost {
        messages: Mutex<Vec<(String, String)>>,
        broadcasts: Mutex<Vec<String>>,
        console_cmds: Mutex<Vec<String>>,
        velocities: Mutex<Vec<(String, f64, f64, f64)>>,
        balances: Mutex<HashMap<String, f64>>,
        perms: Mutex<Vec<(String, String)>>,
        warnings: Mutex<Vec<String>>,
        infos: Mutex<Vec<String>>,
        blocks: Mutex<HashMap<(String, i64, i64, i64), String>>,
        // New mock state for all 5 API families + particles + player helpers
        player_pos_override: Mutex<Option<PosSnapshot>>,
        sneaking: Mutex<bool>,
        health: Mutex<f64>,
        max_health: Mutex<f64>,
        food: Mutex<i64>,
        gamemode: Mutex<String>,
        fire_ticks: Mutex<i64>,
        held: Mutex<Option<ItemSnapshot>>,
        offhand: Mutex<Option<ItemSnapshot>>,
        armor: Mutex<ArmorSnapshot>,
        given_items: Mutex<Vec<(String, ItemSpec)>>,
        open_guis: Mutex<HashMap<String, MockGuiEntry>>,
        entities: Mutex<HashMap<String, MockEntityEntry>>,
        removed_entities: Mutex<Vec<String>>,
        entity_teleports: Mutex<Vec<MockTeleportEntry>>,
        entity_damages: Mutex<Vec<(String, f64)>>,
        particles: Mutex<Vec<String>>,
        next_entity_id: Mutex<u64>,
    }

    type MockGuiEntry = (String, i64, Vec<ItemSpec>, String);
    type MockEntityEntry = (String, String, f64, f64, f64);
    type MockTeleportEntry = (String, String, f64, f64, f64);

    impl HostBridge for MockHost {
        fn send_msg(&self, uuid: &str, text: &str) {
            self.messages.lock().push((uuid.to_owned(), text.to_owned()));
        }
        fn send_actionbar(&self, uuid: &str, text: &str) {
            self.messages
                .lock()
                .push((uuid.to_owned(), format!("ACTION:{text}")));
        }
        fn send_title(&self, uuid: &str, title: &str, sub: &str) {
            self.messages
                .lock()
                .push((uuid.to_owned(), format!("TITLE:{title}|{sub}")));
        }
        fn broadcast(&self, text: &str) {
            self.broadcasts.lock().push(text.to_owned());
        }
        fn play_sound(&self, _uuid: &str, _sound: &str, _vol: f64, _pitch: f64) {}
        fn spawn_particle(
            &self,
            world: &str,
            _x: f64,
            _y: f64,
            _z: f64,
            particle: &str,
            count: i64,
        ) {
            self.particles
                .lock()
                .push(format!("world:{world}:{particle}:{count}"));
        }
        fn spawn_particle_ext(
            &self,
            world: &str,
            _x: f64,
            _y: f64,
            _z: f64,
            particle: &str,
            count: i64,
            dx: f64,
            dy: f64,
            dz: f64,
            speed: f64,
        ) {
            self.particles.lock().push(format!(
                "ext:{world}:{particle}:{count}:{dx}:{dy}:{dz}:{speed}"
            ));
        }
        fn spawn_dust_particle(
            &self,
            world: &str,
            _x: f64,
            _y: f64,
            _z: f64,
            r: i64,
            g: i64,
            b: i64,
            size: f64,
            count: i64,
            _dx: f64,
            _dy: f64,
            _dz: f64,
        ) {
            self.particles
                .lock()
                .push(format!("dust:{world}:{r},{g},{b}:{size}:{count}"));
        }
        fn player_spawn_particle(
            &self,
            uuid: &str,
            _x: f64,
            _y: f64,
            _z: f64,
            particle: &str,
            count: i64,
            _dx: f64,
            _dy: f64,
            _dz: f64,
            speed: f64,
        ) {
            self.particles
                .lock()
                .push(format!("player:{uuid}:{particle}:{count}:{speed}"));
        }
        fn online_players(&self) -> Vec<String> {
            vec!["00000000-0000-0000-0000-000000000001".to_owned()]
        }
        fn player_name(&self, _uuid: &str) -> String {
            "Alex".to_owned()
        }
        fn player_pos(&self, _uuid: &str) -> Option<PosSnapshot> {
            Some(
                self.player_pos_override
                    .lock()
                    .clone()
                    .unwrap_or(PosSnapshot {
                        world: "world".to_owned(),
                        x: 10.0,
                        y: 64.0,
                        z: -5.0,
                        yaw: 0.0,
                        pitch: 0.0,
                    }),
            )
        }
        fn player_world(&self, _uuid: &str) -> String {
            "world".to_owned()
        }
        fn player_has_perm(&self, uuid: &str, perm: &str) -> bool {
            self.perms
                .lock()
                .iter()
                .any(|(u, p)| u == uuid && p == perm)
        }
        fn player_is_sneaking(&self, _uuid: &str) -> bool {
            *self.sneaking.lock()
        }
        fn player_is_op(&self, _uuid: &str) -> bool {
            false
        }
        fn held_item(&self, _uuid: &str) -> Option<ItemSnapshot> {
            self.held.lock().clone().or_else(|| {
                Some(ItemSnapshot {
                    id: "minecraft:diamond_boots".to_owned(),
                    name: "Bounce Boots".to_owned(),
                    lore: vec!["Jump!".to_owned()],
                    amount: 1,
                    custom_model_data: 0,
                    unbreakable: false,
                    pdc: HashMap::new(),
                    snbt: String::new(),
                })
            })
        }
        fn offhand_item(&self, _uuid: &str) -> Option<ItemSnapshot> {
            self.offhand.lock().clone()
        }
        fn player_armor(&self, _uuid: &str) -> ArmorSnapshot {
            self.armor.lock().clone()
        }
        fn player_health(&self, _uuid: &str) -> f64 {
            let hp = *self.health.lock();
            if hp == 0.0 { 20.0 } else { hp }
        }
        fn player_max_health(&self, _uuid: &str) -> f64 {
            let max = *self.max_health.lock();
            if max == 0.0 { 20.0 } else { max }
        }
        fn set_health(&self, _uuid: &str, hp: f64) {
            *self.health.lock() = hp;
        }
        fn player_food(&self, _uuid: &str) -> i64 {
            *self.food.lock()
        }
        fn set_food(&self, _uuid: &str, food: i64) {
            *self.food.lock() = food.clamp(0, 20);
        }
        fn player_gamemode(&self, _uuid: &str) -> String {
            let gm = self.gamemode.lock().clone();
            if gm.is_empty() {
                "survival".to_owned()
            } else {
                gm
            }
        }
        fn extinguish(&self, _uuid: &str) {
            *self.fire_ticks.lock() = 0;
        }
        fn set_fire_ticks(&self, _uuid: &str, ticks: i64) {
            *self.fire_ticks.lock() = ticks;
        }
        fn set_velocity(&self, uuid: &str, vx: f64, vy: f64, vz: f64) {
            self.velocities
                .lock()
                .push((uuid.to_owned(), vx, vy, vz));
        }
        fn teleport(&self, _uuid: &str, _world: &str, _x: f64, _y: f64, _z: f64) {}
        fn heal(&self, _uuid: &str, _amount: f64) {}
        fn damage(&self, uuid: &str, amount: f64) {
            self.damage_entity(uuid, amount);
        }
        fn damage_entity(&self, entity_uuid: &str, amount: f64) {
            self.entity_damages
                .lock()
                .push((entity_uuid.to_owned(), amount));
        }
        fn give_item(&self, _uuid: &str, _id: &str, _amount: i64, _name: &str, _lore: &str) {}
        fn give_item_ext(&self, uuid: &str, spec: ItemSpec) {
            self.given_items.lock().push((uuid.to_owned(), spec));
        }
        fn set_held_pdc(&self, _uuid: &str, key: &str, val: &str) {
            let mut held = self.held.lock();
            if let Some(ref mut item) = *held {
                item.pdc.insert(key.to_owned(), val.to_owned());
            }
        }
        fn remove_held(&self, _uuid: &str, _amount: i64) {}
        fn set_block(&self, world: &str, x: i64, y: i64, z: i64, block: &str) {
            self.blocks
                .lock()
                .insert((world.to_owned(), x, y, z), block.to_owned());
        }
        fn get_block(&self, world: &str, x: i64, y: i64, z: i64) -> String {
            self.blocks
                .lock()
                .get(&(world.to_owned(), x, y, z))
                .cloned()
                .unwrap_or_else(|| "minecraft:air".to_owned())
        }
        fn give_effect(&self, _uuid: &str, _effect: &str, _secs: i64, _amp: i64) {}
        fn kick(&self, _uuid: &str, _reason: &str) {}
        fn run_console(&self, cmd: &str) {
            self.console_cmds.lock().push(cmd.to_owned());
        }
        fn run_player(&self, _uuid: &str, _cmd: &str) {}
        fn open_gui(
            &self,
            uuid: &str,
            title: &str,
            rows: i64,
            items: Vec<ItemSpec>,
            click_fn: &str,
        ) {
            self.open_guis
                .lock()
                .insert(uuid.to_owned(), (title.to_owned(), rows, items, click_fn.to_owned()));
        }
        fn close_gui(&self, uuid: &str) {
            self.open_guis.lock().remove(uuid);
        }
        fn entities_near(
            &self,
            world: &str,
            x: f64,
            y: f64,
            z: f64,
            radius: f64,
        ) -> Vec<EntitySnapshot> {
            let r_sq = radius * radius;
            let mut out = Vec::new();
            for (id, (ew, et, ex, ey, ez)) in self.entities.lock().iter() {
                if ew == world {
                    let d_sq = (ex - x).powi(2) + (ey - y).powi(2) + (ez - z).powi(2);
                    if d_sq <= r_sq {
                        out.push(EntitySnapshot {
                            uuid: id.clone(),
                            entity_type: et.clone(),
                            x: *ex,
                            y: *ey,
                            z: *ez,
                            dist: d_sq.sqrt(),
                        });
                    }
                }
            }
            out.sort_by(|a, b| a.dist.partial_cmp(&b.dist).unwrap_or(std::cmp::Ordering::Equal));
            out
        }
        fn spawn_entity(
            &self,
            world: &str,
            x: f64,
            y: f64,
            z: f64,
            entity_type: &str,
            _name: &str,
            _health: f64,
        ) -> String {
            let mut next = self.next_entity_id.lock();
            *next += 1;
            let id = format!("ent-{}", *next);
            self.entities
                .lock()
                .insert(id.clone(), (world.to_owned(), entity_type.to_owned(), x, y, z));
            id
        }
        fn launch_projectile(&self, uuid: &str, entity_type: &str, speed: f64) -> String {
            let pos = self.player_pos(uuid).unwrap_or(PosSnapshot {
                world: "world".to_owned(),
                x: 0.0,
                y: 0.0,
                z: 0.0,
                yaw: 0.0,
                pitch: 0.0,
            });
            let (dx, dy, dz) = crate::convert::facing_unit_vector(pos.yaw, pos.pitch);
            let id = self.spawn_entity(&pos.world, pos.x, pos.y + 1.62, pos.z, entity_type, "", 0.0);
            self.velocities
                .lock()
                .push((id.clone(), dx * speed, dy * speed, dz * speed));
            id
        }
        fn entity_set_velocity(&self, entity_uuid: &str, vx: f64, vy: f64, vz: f64) {
            self.set_velocity(entity_uuid, vx, vy, vz);
        }
        fn entity_teleport(&self, entity_uuid: &str, world: &str, x: f64, y: f64, z: f64) {
            self.entity_teleports
                .lock()
                .push((entity_uuid.to_owned(), world.to_owned(), x, y, z));
        }
        fn entity_remove(&self, entity_uuid: &str) {
            self.entities.lock().remove(entity_uuid);
            self.removed_entities.lock().push(entity_uuid.to_owned());
        }
        fn target_block(&self, uuid: &str, max_dist: f64) -> Option<TargetBlockSnapshot> {
            let pos = self.player_pos(uuid)?;
            let eye = if self.player_is_sneaking(uuid) {
                1.27
            } else {
                1.62
            };
            let (dx, dy, dz) = crate::convert::facing_unit_vector(pos.yaw, pos.pitch);
            let mut t = 0.25;
            while t <= max_dist {
                let bx = (pos.x + dx * t).floor() as i64;
                let by = (pos.y + eye + dy * t).floor() as i64;
                let bz = (pos.z + dz * t).floor() as i64;
                let b = self.get_block(&pos.world, bx, by, bz);
                if b != "minecraft:air" && !b.is_empty() {
                    return Some(TargetBlockSnapshot {
                        world: pos.world,
                        x: bx,
                        y: by,
                        z: bz,
                        block: b,
                    });
                }
                t += 0.25;
            }
            None
        }
        fn eco_balance(&self, uuid: &str) -> f64 {
            *self.balances.lock().get(uuid).unwrap_or(&0.0)
        }
        fn eco_withdraw(&self, uuid: &str, amount: f64) -> bool {
            let mut map = self.balances.lock();
            let bal = map.entry(uuid.to_owned()).or_insert(0.0);
            if *bal >= amount {
                *bal -= amount;
                true
            } else {
                false
            }
        }
        fn eco_deposit(&self, uuid: &str, amount: f64) -> bool {
            let mut map = self.balances.lock();
            *map.entry(uuid.to_owned()).or_insert(0.0) += amount;
            true
        }
        fn log_info(&self, msg: &str) {
            self.infos.lock().push(msg.to_owned());
        }
        fn log_warn(&self, msg: &str) {
            self.warnings.lock().push(msg.to_owned());
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "scriptcore_test_{tag}_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn discovery_skips_dash_prefixed_and_isolates_syntax_errors() {
        let dir = temp_dir("isolation");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("good.rhai"),
            r#"
            on_event("join", "on_join");
            fn on_join(ev) {
                send_msg(ev.player, color("&aWelcome " + ev.name));
            }
            "#,
        )
        .expect("write good.rhai");
        fs::write(
            scripts.join("-disabled.rhai"),
            "this is intentionally invalid syntax !!!",
        )
        .expect("write -disabled.rhai");
        fs::write(scripts.join("broken.rhai"), "fn oops( { bad syntax")
            .expect("write broken.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");

        let report = mgr.reload_all();
        assert_eq!(report.active, 1);
        assert_eq!(report.disabled, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].0, "broken");

        // Good script still runs despite broken.rhai failing!
        let payload = event_map([
            ("player", Dynamic::from("u1")),
            ("name", Dynamic::from("Alex")),
        ]);
        let cancelled = mgr.dispatch_event("join", payload);
        assert!(!cancelled);
        assert_eq!(
            host.messages.lock().as_slice(),
            &[("u1".to_owned(), "\u{00a7}aWelcome Alex".to_owned())]
        );

        let disabled_info = mgr.script_info("disabled").expect("disabled info");
        assert_eq!(disabled_info.status, ScriptStatus::Disabled);
        let broken_info = mgr.script_info("broken").expect("broken info");
        assert!(matches!(broken_info.status, ScriptStatus::Error(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enable_and_disable_rename_roundtrip() {
        let dir = temp_dir("toggle");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("-bounce.rhai"),
            r#"
            on_event("sneak", "on_sneak");
            fn on_sneak(ev) {
                if ev.sneaking {
                    set_velocity(ev.player, 0.0, 1.2, 0.0);
                }
            }
            "#,
        )
        .expect("write -bounce.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");

        let report = mgr.reload_all();
        assert_eq!(report.active, 0);
        assert_eq!(report.disabled, 1);

        // Enable -> renames -bounce.rhai to bounce.rhai and loads immediately
        let en = mgr.enable_script("bounce").expect("enable bounce");
        assert_eq!(en.active, 1);
        assert!(scripts.join("bounce.rhai").is_file());
        assert!(!scripts.join("-bounce.rhai").is_file());

        mgr.dispatch_event(
            "sneak",
            event_map([
                ("player", Dynamic::from("p1")),
                ("sneaking", Dynamic::from(true)),
            ]),
        );
        assert_eq!(host.velocities.lock().len(), 1);

        // Disable -> unloads and renames bounce.rhai to -bounce.rhai
        mgr.disable_script("bounce").expect("disable bounce");
        assert!(!scripts.join("bounce.rhai").is_file());
        assert!(scripts.join("-bounce.rhai").is_file());
        assert_eq!(mgr.counts(), (0, 1, 0));

        // Events no longer fire
        mgr.dispatch_event(
            "sneak",
            event_map([
                ("player", Dynamic::from("p1")),
                ("sneaking", Dynamic::from(true)),
            ]),
        );
        assert_eq!(host.velocities.lock().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_and_timer_registration_and_dispatch() {
        let dir = temp_dir("cmd_timer");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("features.rhai"),
            r#"
            // @allow economy
            register_command("bonus", "server.bonus", "cmd_bonus");
            every_ticks(2, "on_pulse");
            on_event("chat", "on_chat");

            fn cmd_bonus(sender, args) {
                eco_deposit(sender, 50.0);
                let bal = eco_balance(sender);
                var_set("last_bonus", sender);
                "Balance: " + bal
            }

            fn on_pulse() {
                broadcast("tick-pulse");
            }

            fn on_chat(ev) {
                if ev.message == "bad" {
                    return false;
                }
                true
            }
            "#,
        )
        .expect("write features.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr =
            ScriptManager::new(dir.clone(), host.clone(), vars.clone()).expect("create manager");
        let report = mgr.reload_all();
        assert_eq!(report.active, 1);

        // Missing permission denied
        let denied = mgr
            .dispatch_command("bonus", "u1", vec![])
            .expect("command exists");
        assert!(denied.is_err());

        // Grant permission and run
        host.perms
            .lock()
            .push(("u1".to_owned(), "server.bonus".to_owned()));
        let ok = mgr
            .dispatch_command("bonus", "u1", vec![])
            .expect("command exists")
            .expect("command succeeds");
        assert_eq!(ok.into_string().expect("string"), "Balance: 50.0");
        assert_eq!(vars.get("last_bonus").as_deref(), Some("u1"));

        // Chat cancellation
        assert!(mgr.dispatch_event("chat", event_map([("message", Dynamic::from("bad"))])));
        assert!(!mgr.dispatch_event("chat", event_map([("message", Dynamic::from("hi"))])));

        // Timer fires every 2 ticks
        mgr.on_server_tick();
        assert_eq!(host.broadcasts.lock().len(), 0);
        mgr.on_server_tick();
        assert_eq!(host.broadcasts.lock().len(), 1);
        mgr.on_server_tick();
        assert_eq!(host.broadcasts.lock().len(), 1);
        mgr.on_server_tick();
        assert_eq!(host.broadcasts.lock().len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sandbox_max_operations_stops_infinite_loop() {
        let dir = temp_dir("sandbox");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("runaway.rhai"),
            r#"
            let i = 0;
            loop {
                i += 1;
            }
            "#,
        )
        .expect("write runaway.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host, vars).expect("create manager");
        let report = mgr.reload_all();
        assert_eq!(report.active, 0);
        assert_eq!(report.errors.len(), 1);
        assert!(
            report.errors[0].1.to_lowercase().contains("operation"),
            "unexpected error: {}",
            report.errors[0].1
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_sandbox_rejects_path_traversal_and_allows_local_rw() {
        let dir = temp_dir("files");
        write_sandboxed_file(&dir, "notes/hello.txt", "xin chao").expect("write ok");
        assert_eq!(
            read_sandboxed_file(&dir, "notes/hello.txt").expect("read ok"),
            "xin chao"
        );
        assert!(read_sandboxed_file(&dir, "../secret.txt").is_err());
        assert!(read_sandboxed_file(&dir, "notes/../../etc/passwd").is_err());
        assert!(read_sandboxed_file(&dir, "/abs/path.txt").is_err());
        assert!(write_sandboxed_file(&dir, "..\\escape.txt", "nope").is_err());

        // Also test from inside a Rhai script
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");
        fs::write(
            scripts.join("io.rhai"),
            r#"
            on_event("join", "test_io");
            fn test_io(ev) {
                let s = read_text_file("../escape.txt");
            }
            "#,
        )
        .expect("write io.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);
        mgr.dispatch_event("join", event_map([]));
        assert!(
            !host.warnings.lock().is_empty(),
            "expected sandbox warning on traversal"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_wal_variables_persist_across_reopen() {
        let dir = temp_dir("sqlite_wal");
        let db_path = dir.join("variables.db");

        {
            let store = VarStore::open(&db_path).expect("open db");
            store.set("player.alex.kills", "42").expect("set");
            store.set("player.alex.rank", "VIP").expect("set");
            store.set("server.motd", "Hello").expect("set");
            assert!(store.exists("player.alex.kills"));
            assert_eq!(store.keys_with_prefix("player.alex.").len(), 2);
            assert!(store.delete("server.motd"));
            assert!(!store.exists("server.motd"));
        }

        // Reopen and verify persistence
        let store2 = VarStore::open(&db_path).expect("reopen db");
        assert_eq!(store2.get("player.alex.kills").as_deref(), Some("42"));
        assert_eq!(store2.get("player.alex.rank").as_deref(), Some("VIP"));
        assert_eq!(store2.get("server.motd"), None);
        assert_eq!(store2.count(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn color_and_strip_helpers_work() {
        let colored = translate_color("&aHello &l&6World&r &z");
        assert_eq!(colored, "\u{00a7}aHello \u{00a7}l\u{00a7}6World\u{00a7}r &z");
        assert_eq!(strip_color(&colored), "Hello World &z");
    }

    #[test]
    fn chest_gui_open_click_and_close_dispatch() {
        let dir = temp_dir("gui");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("menu.rhai"),
            r#"
            on_event("join", "on_join");
            fn on_join(ev) {
                let items = [
                    #{ slot: 13, id: "minecraft:diamond", amount: 2, name: "&bReward", lore: ["Click me"], glow: true }
                ];
                open_gui(ev.player, "&6Shop", 3, items, "on_menu_click");
            }
            fn on_menu_click(player, slot, button, is_shift) {
                send_msg(player, "clicked:" + slot + ":" + button + ":" + is_shift);
                if slot == 13 {
                    return "close";
                }
                false
            }
            "#,
        )
        .expect("write menu.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);

        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        {
            let guis = host.open_guis.lock();
            let (title, rows, items, click_fn) = guis.get("p1").expect("gui opened");
            assert_eq!(title, "&6Shop");
            assert_eq!(*rows, 3);
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].slot, 13);
            assert_eq!(items[0].amount, 2);
            assert!(items[0].glow);
            assert_eq!(click_fn, "on_menu_click");
        }

        let res = mgr
            .invoke_function(
                "on_menu_click",
                vec![
                    Dynamic::from("p1"),
                    Dynamic::from(13_i64),
                    Dynamic::from(0_i64),
                    Dynamic::from(true),
                ],
            )
            .expect("callback result");
        assert_eq!(res.into_string().expect("string"), "close");
        assert_eq!(
            host.messages.lock().as_slice(),
            &[("p1".to_owned(), "clicked:13:0:true".to_owned())]
        );

        let keep = mgr
            .invoke_function(
                "on_menu_click",
                vec![
                    Dynamic::from("p1"),
                    Dynamic::from(1_i64),
                    Dynamic::from(1_i64),
                    Dynamic::from(false),
                ],
            )
            .expect("keep result");
        assert!(!keep.as_bool().expect("bool"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdc_custom_model_data_sneak_and_item_cache_helpers() {
        let dir = temp_dir("pdc");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("items.rhai"),
            r#"
            on_event("join", "test_items");
            fn test_items(ev) {
                let p = ev.player;
                give_item_ext(p, #{
                    id: "minecraft:stick",
                    amount: 1,
                    name: "&eMagic Wand",
                    lore: ["Line 1", "Line 2"],
                    custom_model_data: 777,
                    glow: true,
                    unbreakable: true,
                    pdc: #{ wand_type: "fire", tier: "3" }
                });
                let cmd = held_custom_model_data(p);
                let wt = held_item_pdc(p, "wand_type");
                let snbt = item_nbt_snbt(p);
                set_held_pdc(p, "charges", "10");
                let wt2 = held_item_pdc(p, "charges");
                let snk = player_is_sneaking(p);
                let off = offhand_item(p);
                let arm = player_armor(p);
                send_msg(p, "" + cmd + "|" + wt + "|" + wt2 + "|" + snk + "|" + snbt + "|" + off.id + "|" + arm.helmet.id);
            }
            "#,
        )
        .expect("write items.rhai");

        let host = Arc::new(MockHost::default());
        let mut pdc = HashMap::new();
        pdc.insert("scriptcore:wand_type".to_owned(), "fire".to_owned());
        *host.held.lock() = Some(ItemSnapshot {
            id: "minecraft:stick".to_owned(),
            name: "Magic Wand".to_owned(),
            lore: vec!["Line 1".to_owned()],
            amount: 1,
            custom_model_data: 777,
            unbreakable: true,
            pdc,
            snbt: "{id:\"minecraft:stick\",count:1}".to_owned(),
        });
        *host.offhand.lock() = Some(ItemSnapshot {
            id: "minecraft:shield".to_owned(),
            amount: 1,
            ..ItemSnapshot::default()
        });
        *host.armor.lock() = ArmorSnapshot {
            helmet: Some(ItemSnapshot {
                id: "minecraft:diamond_helmet".to_owned(),
                amount: 1,
                ..ItemSnapshot::default()
            }),
            ..ArmorSnapshot::default()
        };
        *host.sneaking.lock() = true;

        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);
        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));

        assert_eq!(host.given_items.lock().len(), 1);
        let msg = &host.messages.lock()[0].1;
        assert_eq!(
            msg,
            "777|fire|10|true|{id:\"minecraft:stick\",count:1}|minecraft:shield|minecraft:diamond_helmet"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn entities_projectiles_and_entity_spawn_event() {
        let dir = temp_dir("entities");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("mobs.rhai"),
            r#"
            on_event("join", "run_test");
            on_event("entity_spawn", "on_spawn");
            fn run_test(ev) {
                let z = spawn_entity("world", 2.0, 64.0, 0.0, "minecraft:zombie", "&cBoss", 40.0);
                let proj = launch_projectile(ev.player, "minecraft:snowball", 1.5);
                entity_set_velocity(z, 0.0, 0.5, 0.0);
                entity_teleport(z, "world", 3.0, 65.0, 1.0);
                damage_entity(z, 5.0);
                let near = entities_near("world", 0.0, 64.0, 0.0, 15.0);
                send_msg(ev.player, "" + near.len() + "|" + near[0].type + "|" + proj);
                entity_remove(z);
            }
            fn on_spawn(ev) {
                if ev.type == "minecraft:creeper" {
                    return false;
                }
                true
            }
            "#,
        )
        .expect("write mobs.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);

        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(host.entity_teleports.lock().len(), 1);
        assert_eq!(host.entity_damages.lock().len(), 1);
        assert_eq!(host.removed_entities.lock().len(), 1);
        assert_eq!(host.velocities.lock().len(), 2); // projectile + zombie
        assert!(host.messages.lock()[0].1.starts_with("2|minecraft:zombie|ent-2"));

        // entity_spawn cancellation
        let cancelled = mgr.dispatch_event(
            "entity_spawn",
            event_map([
                ("entity", Dynamic::from("e1")),
                ("type", Dynamic::from("minecraft:creeper")),
            ]),
        );
        assert!(cancelled);
        let allowed = mgr.dispatch_event(
            "entity_spawn",
            event_map([
                ("entity", Dynamic::from("e2")),
                ("type", Dynamic::from("minecraft:zombie")),
            ]),
        );
        assert!(!allowed);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn facing_unit_vectors_eye_pos_and_target_block() {
        let eps = 1e-6;
        let check = |yaw: f64, pitch: f64, ex: f64, ey: f64, ez: f64| {
            let (x, y, z) = crate::convert::facing_unit_vector(yaw, pitch);
            assert!(
                (x - ex).abs() < eps && (y - ey).abs() < eps && (z - ez).abs() < eps,
                "yaw={yaw} pitch={pitch}: got ({x},{y},{z}), expected ({ex},{ey},{ez})"
            );
        };
        check(0.0, 0.0, 0.0, 0.0, 1.0);
        check(90.0, 0.0, -1.0, 0.0, 0.0);
        check(-90.0, 0.0, 1.0, 0.0, 0.0);
        check(0.0, -90.0, 0.0, 1.0, 0.0);
        check(0.0, 90.0, 0.0, -1.0, 0.0);

        let dir = temp_dir("raycast");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("ray.rhai"),
            r#"
            on_event("join", "test_ray");
            fn test_ray(ev) {
                let p = ev.player;
                let eye = player_eye_pos(p);
                let face = player_facing(p);
                let hit = target_block(p, 10.0);
                send_msg(p, "" + eye.y + "|" + face.z + "|" + hit.x + "," + hit.y + "," + hit.z + "," + hit.block);
            }
            "#,
        )
        .expect("write ray.rhai");

        let host = Arc::new(MockHost::default());
        *host.player_pos_override.lock() = Some(PosSnapshot {
            world: "world".to_owned(),
            x: 0.5,
            y: 64.0,
            z: 0.5,
            yaw: 0.0,
            pitch: 0.0,
        });
        host.set_block("world", 0, 65, 4, "minecraft:stone");

        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);

        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(
            host.messages.lock()[0].1,
            "65.62|1.0|0,65,4,minecraft:stone"
        );

        // Verify sneaking eye offset = 1.27
        *host.sneaking.lock() = true;
        host.set_block("world", 0, 65, 4, "minecraft:gold_block");
        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(
            host.messages.lock()[1].1,
            "65.27|1.0|0,65,4,minecraft:gold_block"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_yaml_and_sandboxed_yaml_file_roundtrip() {
        let dir = temp_dir("serde_yaml");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("cfg.rhai"),
            r#"
            // @allow file_write
            on_event("join", "run_serde");
            fn run_serde(ev) {
                let obj = #{ name: "Toka", count: 3, tags: ["a", "b"] };
                let j = json_stringify(obj);
                let parsed_j = json_parse(j);
                let y = yaml_stringify(parsed_j);
                let parsed_y = yaml_parse(y);
                save_yaml_file("config/test.yml", parsed_y);
                let loaded = load_yaml_file("config/test.yml");
                send_msg(ev.player, loaded.name + ":" + loaded.count + ":" + loaded.tags[1]);
                // Traversal must be rejected!
                let bad = load_yaml_file("../secret.yml");
            }
            "#,
        )
        .expect("write cfg.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);

        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(host.messages.lock()[0].1, "Toka:3:b");
        assert!(dir.join("config/test.yml").is_file());
        assert!(
            !host.warnings.lock().is_empty(),
            "expected sandbox traversal warning on load_yaml_file"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rich_particles_and_common_player_helpers() {
        let dir = temp_dir("particles_player");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");

        fs::write(
            scripts.join("fx.rhai"),
            r#"
            on_event("join", "run_fx");
            fn run_fx(ev) {
                let p = ev.player;
                spawn_particle("world", 1.0, 2.0, 3.0, "flame", 5);
                spawn_particle_ext("world", 1.0, 2.0, 3.0, "smoke", 8, 0.2, 0.3, 0.2, 0.01);
                spawn_dust_particle("world", 1.0, 2.0, 3.0, 255, 0, 128, 1.5, 4, 0.1, 0.1, 0.1);
                player_spawn_particle(p, 1.0, 2.0, 3.0, "heart", 2, 0.1, 0.1, 0.1, 0.0);
                set_health(p, 15.5);
                set_food(p, 12);
                set_fire_ticks(p, 60);
                extinguish(p);
                let info = "" + player_health(p) + "|" + player_max_health(p) + "|" + player_food(p) + "|" + player_gamemode(p);
                send_msg(p, info);
            }
            "#,
        )
        .expect("write fx.rhai");

        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);

        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(host.particles.lock().len(), 4);
        assert_eq!(host.particles.lock()[0], "world:world:flame:5");
        assert_eq!(host.particles.lock()[1], "ext:world:smoke:8:0.2:0.3:0.2:0.01");
        assert_eq!(host.particles.lock()[2], "dust:world:255,0,128:1.5:4");
        assert_eq!(host.particles.lock()[3], "player:p1:heart:2:0");
        assert_eq!(*host.fire_ticks.lock(), 0);
        assert_eq!(host.messages.lock()[0].1, "15.5|20.0|12|survival");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn capability_gates_default_deny_and_eco_rejects_bad_amounts() {
        use crate::host::ScriptCapabilities;

        let default_caps = ScriptCapabilities::from_source("on_event(\"join\", \"f\");");
        assert!(!default_caps.console);
        assert!(!default_caps.player_cmd);
        assert!(!default_caps.file_write);
        assert!(!default_caps.economy);
        assert!(!default_caps.world_edit);

        let opt_in = ScriptCapabilities::from_source("// @allow economy, file_write\n");
        assert!(opt_in.economy);
        assert!(opt_in.file_write);
        assert!(!opt_in.console);

        let dir = temp_dir("caps_deny");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");
        fs::write(
            scripts.join("untrusted.rhai"),
            r#"
            on_event("join", "run_untrusted");
            fn run_untrusted(ev) {
                let ok1 = eco_withdraw(ev.player, 10.0);
                let ok2 = eco_withdraw(ev.player, -5.0);
                let ok3 = eco_deposit(ev.player, 10.0);
                send_msg(ev.player, "" + ok1 + "," + ok2 + "," + ok3);
            }
            "#,
        )
        .expect("write untrusted.rhai");
        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        assert_eq!(mgr.reload_all().active, 1);
        mgr.dispatch_event("join", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(host.messages.lock()[0].1, "false,false,false");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_json_and_snbt_lore_and_custom_name_cleanly() {
        let json_name = r#"{"text":"§e§lSách Đào 3x3"}"#;
        assert_eq!(host::parse_text_component_plain(json_name), "§e§lSách Đào 3x3");

        let nested_lore = r#"["\"---\"","\"§f✦ HIỆU ỨNG\"","{\"text\":\"§aOK\",\"extra\":[{\"text\":\"!\"}]}"]"#;
        assert_eq!(
            host::parse_lore_component(nested_lore),
            vec!["---", "§f✦ HIỆU ỨNG", "§aOK!"]
        );

        let snbt_lore = r#"['"Dòng 1"', '"Dòng 2"']"#;
        assert_eq!(host::parse_lore_component(snbt_lore), vec!["Dòng 1", "Dòng 2"]);
    }

    #[test]
    fn new_host_apis_and_network_capability_gate() {
        let dir = temp_dir("new_host_apis");
        let scripts = dir.join("scripts");
        fs::create_dir_all(&scripts).expect("create scripts dir");
        fs::write(
            scripts.join("probe.rhai"),
            r#"
            on_event("toggle_flight", "on_fl");
            on_event("fish", "on_f");
            on_event("projectile_hit", "on_ph");
            on_event("inventory_click", "on_ic");
            fn on_fl(ev) {
                let g = is_gliding(ev.player);
                let gr = is_on_ground(ev.player);
                let fl = is_flying(ev.player);
                let af = allow_flight(ev.player);
                set_allow_flight(ev.player, true);
                set_flying(ev.player, false);
                set_freeze_ticks(ev.player, 60);
                set_item_lore(ev.player, "&aLine 1|&eLine 2");
                let hook = fish_hook(ev.player);
                let net = http_post_json("https://example.com/hook", "{}");
                send_msg(ev.player, "" + g + "," + gr + "," + fl + "," + af + "," + hook.len() + "," + net);
            }
            fn on_f(ev) { send_msg(ev.player, "fish:" + ev.state); }
            fn on_ph(ev) { send_msg(ev.shooter, "hit:" + ev.x + "," + ev.y + "," + ev.z); }
            fn on_ic(ev) { send_msg(ev.player, "inv:" + ev.slot + ":" + ev.cursor); }
            "#,
        )
        .expect("write probe.rhai");
        let host = Arc::new(MockHost::default());
        let vars = Arc::new(VarStore::open_in_memory().expect("open mem db"));
        let mgr = ScriptManager::new(dir.clone(), host.clone(), vars).expect("create manager");
        let rep = mgr.reload_all();
        assert_eq!(rep.active, 1);
        assert!(rep.errors.is_empty());

        mgr.dispatch_event("toggle_flight", event_map([("player", Dynamic::from("p1"))]));
        assert_eq!(host.messages.lock()[0].1, "false,false,false,false,0,false");

        mgr.dispatch_event(
            "fish",
            event_map([("player", Dynamic::from("p1")), ("state", Dynamic::from(2i64))]),
        );
        assert_eq!(host.messages.lock()[1].1, "fish:2");

        mgr.dispatch_event(
            "projectile_hit",
            event_map([
                ("shooter", Dynamic::from("p1")),
                ("x", Dynamic::from(10i64)),
                ("y", Dynamic::from(64i64)),
                ("z", Dynamic::from(-5i64)),
            ]),
        );
        assert_eq!(host.messages.lock()[2].1, "hit:10,64,-5");

        mgr.dispatch_event(
            "inventory_click",
            event_map([
                ("player", Dynamic::from("p1")),
                ("slot", Dynamic::from(5i64)),
                ("cursor", Dynamic::from("minecraft:enchanted_book")),
            ]),
        );
        assert_eq!(host.messages.lock()[3].1, "inv:5:minecraft:enchanted_book");

        let _ = fs::remove_dir_all(&dir);
    }
}
