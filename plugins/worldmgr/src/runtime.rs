//! Live event hooks and periodic timeLock / weatherHold enforcer for `worldmgr`.

use std::sync::Arc;

use soulshale_abi::events::{interact, portal_kind, regain_reason};
use soulshale_plugin::abi::{Location, WorldHandle};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{BlockState, Concurrent, Key, Load, Owner, Player, World, event, scheduler};

use crate::WorldMgr;
use crate::config::{BedRespawnMode, SavedLocation, WorldConfig};
use crate::permissions::{
    PERM_ADMIN, PERM_KEEP_INVENTORY, PERM_PORTAL_SIGN, player_has_permission, portal_use_perm,
    world_perm,
};
use crate::portals::{extract_sign_lines_from_snbt, parse_portal_sign};
use crate::state::WorldState;

/// Subscribes to all world, player, entity, block, and portal events.
pub fn register_events(load: &mut Load<WorldMgr, Concurrent>) -> Result<()> {
    // World lifecycle sync
    load.on::<event::WorldLoad>().handle(|plugin, ctx, e| {
        let handle = e.world();
        plugin
            .state
            .register_loaded_world(handle, e.folder(), e.dimension());
        if let Some(wname) = plugin.state.world_name_for_handle(handle)
            && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
        {
            apply_world_config_live(Some(ctx), handle, &wcfg);
        }
        Ok(())
    })?;

    load.on::<event::WorldUnload>().handle(|plugin, _ctx, e| {
        plugin.state.unregister_loaded_world(e.world());
        let _ = plugin.state.save_worlds();
        Ok(())
    })?;

    // Player join: apply forced world gamemode if configured.
    load.on::<event::PlayerJoin>().handle(|plugin, ctx, e| {
        let player = e.player();
        if let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
            && let Some(gm) = wcfg.gamemode.to_abi()
        {
            let _ = ctx.player(player).set_game_mode(i64::from(gm));
        }
        Ok(())
    })?;

    // Player quit: record last position in current world, persist, and clean up trackers.
    load.on::<event::PlayerLeave>().handle(|plugin, ctx, e| {
        let player = e.player();
        plugin.state.gui_menus.close(player);
        let key = abi_support::PlayerKey::from(player);
        plugin.state.teleport_cooldowns.write().remove(&key);
        plugin.state.portal_cooldowns.write().remove(&key);

        if let Some(wname) = plugin.state.world_name_for_handle(e.world()) {
            let loc = ctx.player(player).location().ok().or_else(|| {
                Player::new(player).position().ok().map(|p| Location {
                    world: p.world,
                    pos: p.pos,
                    yaw: p.yaw,
                    pitch: p.pitch,
                })
            });
            if let Some(loc) = loc {
                plugin.state.record_last_position(
                    player,
                    &wname,
                    SavedLocation::new(
                        Some(wname.clone()),
                        loc.pos.x,
                        loc.pos.y,
                        loc.pos.z,
                        loc.yaw,
                        loc.pitch,
                    ),
                );
            }
        }
        Ok(())
    })?;

    // Cross-world teleport: record source position & enforce enter permission / playerLimit.
    load.on::<event::PlayerTeleport>().handle(|plugin, _ctx, e| {
        let from = e.from();
        let to = e.to();
        if from.world.index == to.world.index && from.world.generation == to.world.generation {
            return Ok(());
        }
        let player = e.player();

        if let Some(to_name) = plugin.state.world_name_for_handle(to.world) {
            let cfg = plugin.state.config.read().clone();
            let is_admin = player_has_permission(player, PERM_ADMIN);
            if cfg.use_world_enter_permissions
                && !is_admin
                && !player_has_permission(player, &world_perm("enter", &to_name))
            {
                e.cancel();
                let msg = plugin
                    .state
                    .messages
                    .read()
                    .prefixed("teleport.enter-denied", &[("world", &to_name)]);
                let _ = Player::new(player).send(msg);
                return Ok(());
            }
            if !is_admin
                && let Some((_, wcfg)) = plugin.state.get_world_config(&to_name)
                && wcfg.player_limit >= 0
            {
                let count = plugin.state.online_count_in_world(&to_name);
                if count >= wcfg.player_limit as usize {
                    e.cancel();
                    let limit_str = wcfg.player_limit.to_string();
                    let msg = plugin.state.messages.read().prefixed(
                        "teleport.world-full",
                        &[("world", &to_name), ("limit", &limit_str)],
                    );
                    let _ = Player::new(player).send(msg);
                    return Ok(());
                }
            }
        }

        if let Some(from_name) = plugin.state.world_name_for_handle(from.world) {
            plugin.state.record_last_position(
                player,
                &from_name,
                SavedLocation::new(
                    Some(from_name.clone()),
                    from.pos.x,
                    from.pos.y,
                    from.pos.z,
                    from.yaw,
                    from.pitch,
                ),
            );
        }
        Ok(())
    })?;

    // World change: enforce destination world gamemode & persist departure position fallback.
    load.on::<event::PlayerChangeWorld>().handle(|plugin, ctx, e| {
        let player = e.player();
        if let Some(to_name) = plugin.state.world_name_for_handle(e.to().world)
            && let Some((_, wcfg)) = plugin.state.get_world_config(&to_name)
            && let Some(gm) = wcfg.gamemode.to_abi()
        {
            let _ = ctx.player(player).set_game_mode(i64::from(gm));
        }
        Ok(())
    })?;

    // Player death: keepInventory per-world / permission.
    load.on::<event::PlayerDeath>().handle(|plugin, _ctx, e| {
        let player = e.player();
        let cfg = plugin.state.config.read().clone();
        let world_keep = plugin
            .state
            .world_name_for_handle(e.world())
            .and_then(|w| plugin.state.get_world_config(&w))
            .and_then(|(_, c)| c.keep_inventory)
            .unwrap_or(false);
        let perm_keep = cfg.keep_inventory_permission_enabled
            && player_has_permission(player, PERM_KEEP_INVENTORY);
        if world_keep || perm_keep {
            e.set_keep_inventory(true);
        }
        Ok(())
    })?;

    // Respawn routing & bedRespawnMode enforcement.
    load.on::<event::PlayerRespawnLocation>().handle(|plugin, _ctx, e| {
        let player = e.player();
        let current_world = Player::new(player)
            .info()
            .ok()
            .and_then(|i| plugin.state.world_name_for_handle(i.world))
            .or_else(|| plugin.state.world_name_for_handle(e.location().world));
        let Some(wname) = current_world else {
            return Ok(());
        };
        let Some((_, wcfg)) = plugin.state.get_world_config(&wname) else {
            return Ok(());
        };

        let ignore_bed = matches!(
            wcfg.bed_respawn_mode,
            BedRespawnMode::Disabled | BedRespawnMode::Ignored
        );
        let using_bed = e.bed() && !e.missing();
        if using_bed && !ignore_bed {
            return Ok(());
        }

        if let Some(ref target_world) = wcfg.respawn_world
            && let Some(dest) = plugin.state.resolve_world_destination(target_world)
            && let Some(handle) = plugin.state.find_loaded_handle(&dest.world)
        {
            e.set_location(dest.to_location(handle));
            return Ok(());
        }

        if (ignore_bed || (!e.bed() && !e.anchor()))
            && let Some(spawn) = wcfg.spawn
            && let Some(handle) = plugin.state.find_loaded_handle(&wname)
        {
            e.set_location(Location {
                world: handle,
                pos: soulshale_plugin::abi::Vec3 {
                    x: spawn.x,
                    y: spawn.y,
                    z: spawn.z,
                },
                yaw: spawn.yaw,
                pitch: spawn.pitch,
            });
        }
        Ok(())
    })?;

    // Bed respawn disabled enforcement.
    load.on::<event::PlayerSpawnChange>().handle(|plugin, _ctx, e| {
        if let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
            && wcfg.bed_respawn_mode == BedRespawnMode::Disabled
        {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("teleport.bed-disabled", &[("world", &wname)]);
            let _ = Player::new(e.player()).send(msg);
        }
        Ok(())
    })?;

    // Per-world PvP rule enforcement.
    load.on::<event::EntityDamage>().handle(|plugin, _ctx, e| {
        let attacker = e.attacker();
        if attacker.to_u128() == 0 || attacker.to_u128() == e.entity().to_u128() {
            return Ok(());
        }
        let player_key = *plugin.state.player_entity_key.read();
        let victim_is_player = (player_key != Key::NONE && e.kind() == player_key.raw())
            || Player::new(e.entity()).info().is_ok();
        if !victim_is_player {
            return Ok(());
        }
        if Player::new(attacker).info().is_err() {
            return Ok(());
        }
        if let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
            && !wcfg.pvp
        {
            e.cancel();
        }
        Ok(())
    })?;

    // Per-world hunger rule enforcement.
    load.on::<event::PlayerFoodLevelChange>()
        .handle(|plugin, ctx, e| {
            let player = e.player();
            let world = Player::new(player).info().ok().map(|i| i.world);
            if let Some(wh) = world
                && let Some(wname) = plugin.state.world_name_for_handle(wh)
                && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
                && !wcfg.hunger
                && let Ok(current) = ctx.player(player).food()
                && i64::from(e.food_level()) < current
            {
                e.cancel();
            }
            Ok(())
        })?;

    // Per-world natural health regeneration enforcement.
    load.on::<event::EntityRegainHealth>()
        .handle(|plugin, _ctx, e| {
            if !matches!(e.reason(), regain_reason::REGEN | regain_reason::SATIATED) {
                return Ok(());
            }
            let player_key = *plugin.state.player_entity_key.read();
            let is_player = (player_key != Key::NONE && e.kind() == player_key.raw())
                || Player::new(e.entity()).info().is_ok();
            if !is_player {
                return Ok(());
            }
            if let Ok(info) = Player::new(e.entity()).info()
                && let Some(wname) = plugin.state.world_name_for_handle(info.world)
                && let Some((_, wcfg)) = plugin.state.get_world_config(&wname)
                && !wcfg.health_regen
            {
                e.cancel();
            }
            Ok(())
        })?;

    // Per-world ice & snow formation enforcement.
    load.on::<event::BlockForm>().handle(|plugin, _ctx, e| {
        let Some(wname) = plugin.state.world_name_for_handle(e.world()) else {
            return Ok(());
        };
        let Some((_, wcfg)) = plugin.state.get_world_config(&wname) else {
            return Ok(());
        };
        if wcfg.form_ice && wcfg.form_snow {
            return Ok(());
        }
        if let Ok(kind) = BlockState(e.new_state()).kind()
            && let Ok(name) = kind.name()
        {
            let block_ice =
                !wcfg.form_ice && (name == "minecraft:ice" || name == "minecraft:frosted_ice");
            let block_snow =
                !wcfg.form_snow && (name == "minecraft:snow" || name == "minecraft:snow_block");
            if block_ice || block_snow {
                e.cancel();
            }
        }
        Ok(())
    })?;

    // Per-world deniedCreatures / allowedEntities enforcement.
    load.on::<event::EntitySpawn>().handle(|plugin, _ctx, e| {
        let Some(wname) = plugin.state.world_name_for_handle(e.at().world) else {
            return Ok(());
        };
        let Some((_, wcfg)) = plugin.state.get_world_config(&wname) else {
            return Ok(());
        };
        if wcfg.denied_creatures.is_empty() && wcfg.allowed_entities.is_empty() {
            return Ok(());
        }
        if let Ok(kind_name) = Key::from_raw(e.kind()).name()
            && !wcfg.is_entity_allowed(&kind_name)
        {
            e.cancel();
        }
        Ok(())
    })?;

    // Optional per-world build permissions.
    load.on::<event::BlockBreak>().handle(|plugin, _ctx, e| {
        if !plugin.state.config.read().use_world_build_permissions {
            return Ok(());
        }
        if let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && !player_has_permission(e.player(), &world_perm("build", &wname))
        {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("teleport.build-denied", &[("world", &wname)]);
            let _ = Player::new(e.player()).send(msg);
        }
        Ok(())
    })?;

    load.on::<event::BlockPlace>().handle(|plugin, _ctx, e| {
        if !plugin.state.config.read().use_world_build_permissions {
            return Ok(());
        }
        if let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && !player_has_permission(e.player(), &world_perm("build", &wname))
        {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("teleport.build-denied", &[("world", &wname)]);
            let _ = Player::new(e.player()).send(msg);
        }
        Ok(())
    })?;

    // Optional per-world chat permissions.
    load.on::<event::PlayerChat>().handle(|plugin, _ctx, e| {
        if !plugin.state.config.read().use_world_chat_permissions {
            return Ok(());
        }
        if let Ok(info) = Player::new(e.player()).info()
            && let Some(wname) = plugin.state.world_name_for_handle(info.world)
            && !player_has_permission(e.player(), &world_perm("chat", &wname))
        {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("teleport.chat-denied", &[("world", &wname)]);
            let _ = Player::new(e.player()).send(msg);
        }
        Ok(())
    })?;

    // Portal sign creation ([portal] on line 0).
    load.on::<event::SignChange>().handle(|plugin, _ctx, e| {
        let lines = e.lines();
        let Some(sign) = parse_portal_sign(&lines) else {
            return Ok(());
        };
        let player = e.player();
        if !player_has_permission(player, PERM_PORTAL_SIGN) {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("portal.sign-denied", &[]);
            let _ = Player::new(player).send(msg);
            return Ok(());
        }
        let line0 = serde_json::json!({"text": "[Portal]", "color": "light_purple", "bold": true}).to_string();
        let line1 = serde_json::json!({"text": sign.target, "color": "aqua"}).to_string();
        let line2 = serde_json::json!({"text": sign.label.unwrap_or_default(), "color": "gray"}).to_string();
        let line3 = serde_json::json!({"text": ""}).to_string();
        let arr = serde_json::json!([line0, line1, line2, line3]).to_string();
        e.set_lines(&Text::plain(arr));

        let msg = plugin
            .state
            .messages
            .read()
            .prefixed("portal.sign-created", &[("portal", &sign.target)]);
        let _ = Player::new(player).send(msg);
        Ok(())
    })?;

    // Portal sign click trigger + optional per-world use permission.
    load.on::<event::PlayerInteract>().handle(|plugin, ctx, e| {
        let player = e.player();
        if e.action() == interact::USE_ON_BLOCK
            && let Ok(kind) = BlockState(e.state()).kind()
            && let Ok(block_name) = kind.name()
            && block_name.contains("sign")
            && let Ok(snbt) = ctx.world(e.world()).block_entity(e.pos())
        {
            let lines = extract_sign_lines_from_snbt(&snbt);
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            if let Some(sign) = parse_portal_sign(&refs) {
                if !player_has_permission(player, &portal_use_perm(&sign.target)) {
                    e.cancel();
                    let msg = plugin
                        .state
                        .messages
                        .read()
                        .prefixed("portal.use-denied", &[("portal", &sign.target)]);
                    let _ = Player::new(player).send(msg);
                    return Ok(());
                }
                e.cancel();
                if plugin.state.allow_portal_trigger(player) {
                    crate::commands::teleport_player_to_target(
                        &plugin.state,
                        player,
                        &sign.target,
                        None,
                    );
                }
                return Ok(());
            }
        }

        if plugin.state.config.read().use_world_use_permissions
            && let Some(wname) = plugin.state.world_name_for_handle(e.world())
            && !player_has_permission(player, &world_perm("use", &wname))
        {
            e.cancel();
            let msg = plugin
                .state
                .messages
                .read()
                .prefixed("teleport.use-denied", &[("world", &wname)]);
            let _ = Player::new(player).send(msg);
        }
        Ok(())
    })?;

    // Nether / End portal routing overrides from worlds.yml (`defaultNetherPortal` / `defaultEndPortal`).
    load.on::<event::EntityPortal>().handle(|plugin, _ctx, e| {
        apply_portal_redirect(&plugin.state, e);
        Ok(())
    })?;

    load.on::<event::EntityPortalReady>().handle(|plugin, _ctx, e| {
        apply_portal_redirect(&plugin.state, e);
        Ok(())
    })?;

    Ok(())
}

fn apply_portal_redirect(state: &WorldState, e: &mut event::PortalEvent<'_>) {
    let Some(from_name) = state.world_name_for_handle(e.from().world) else {
        return;
    };
    let Some((_, wcfg)) = state.get_world_config(&from_name) else {
        return;
    };
    let target_opt = match e.portal() {
        portal_kind::NETHER => wcfg.default_nether_portal.as_deref(),
        portal_kind::END | portal_kind::END_GATEWAY => wcfg.default_end_portal.as_deref(),
        _ => None,
    };
    let Some(target) = target_opt.filter(|s| !s.is_empty()) else {
        return;
    };
    let Some(dest) = state.resolve_destination(target) else {
        return;
    };
    if let Some(handle) = state.find_loaded_handle(&dest.world) {
        e.set_to(dest.to_location(handle));
    }
}

/// Applies configured settings (`difficulty`, `keepInventory`, `time_lock`, `weather`) to a live world.
pub fn apply_world_config_live(ctx: Option<&Ctx<'_>>, handle: WorldHandle, cfg: &WorldConfig) {
    let world = World(handle);
    if let Some(keep_inv) = cfg.keep_inventory {
        let _ = world.set_game_rule("keep_inventory", if keep_inv { "true" } else { "false" });
    }
    if let Some(ticks) = cfg.time_lock {
        let _ = world.set_time(ticks);
    }
    if let Some(weather) = cfg.weather {
        let _ = world.set_weather(weather.to_abi(), if cfg.weather_hold { 6000 } else { 0 });
    }
    let diff = cfg.difficulty.to_abi();
    if let Some(ctx) = ctx {
        if ctx.world(handle).set_difficulty(diff).is_err() {
            let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
                wctx.world(handle).set_difficulty(diff)
            });
        }
    } else {
        let _ = scheduler::run_on(Owner::World(handle), 0, move |wctx| {
            wctx.world(handle).set_difficulty(diff)
        });
    }
}

/// Starts the repeating global task enforcing `timeLock` and `weatherHold` on loaded worlds.
pub fn start_time_weather_enforcer(state: &Arc<WorldState>) {
    let interval = state.config.read().time_lock_interval.max(1);
    let st = Arc::clone(state);
    if let Ok(task_id) = scheduler::every(Owner::Global, interval, interval, move |_ctx| {
        let worlds = st.worlds_snapshot();
        for (wname, wcfg) in &worlds {
            if wcfg.time_lock.is_none() && !(wcfg.weather_hold && wcfg.weather.is_some()) {
                continue;
            }
            let Some(handle) = st.find_loaded_handle(wname) else {
                continue;
            };
            let world = World(handle);
            if let Some(ticks) = wcfg.time_lock {
                let _ = world.set_time(ticks);
            }
            if wcfg.weather_hold
                && let Some(weather) = wcfg.weather
            {
                let _ = world.set_weather(weather.to_abi(), 6000);
            }
        }
        Ok(())
    }) {
        state.tasks.write().push(task_id);
    }
}
