//! Runtime hooks & shared player/world helper operations for `adminsuite`.

use std::sync::Arc;

use abi_support::ffi::read_str;
use soulshale_plugin::abi::{Location, Uuid, Vec3, WorldHandle};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, Load, Player, World, raw, scheduler};

use crate::AdminSuite;
use crate::config::FilterBlockType;
use crate::model::{CmiLocation, format_duration_ms, format_uuid, now_ms};
use crate::state::AdminState;

/// Resolves a loaded world's folder name (`world`, `world_nether`, etc.).
#[must_use]
pub fn world_name(handle: WorldHandle) -> String {
    let mut name = String::from("world");
    let _ = World(handle).info(|info| {
        // SAFETY: Host string is valid during callback.
        if let Ok(folder) = unsafe { read_str(info.folder) }
            && !folder.is_empty()
        {
            name = folder.to_owned();
        }
    });
    name
}

/// Captures a player's current [`CmiLocation`] via `Player::position()` (thread-safe).
#[must_use]
pub fn player_location(uuid: Uuid) -> Option<CmiLocation> {
    let pos = Player::new(uuid).position().ok()?;
    Some(CmiLocation {
        world: world_name(pos.world),
        x: pos.pos.x,
        y: pos.pos.y,
        z: pos.pos.z,
        pitch: pos.pitch,
        yaw: pos.yaw,
    })
}

/// Resolves a [`CmiLocation`] to an ABI [`Location`] by finding its loaded world.
pub fn resolve_abi_location(loc: &CmiLocation) -> Option<Location> {
    let world = World::find(&loc.world).ok()?;
    Some(loc.to_abi(world.0))
}

/// Teleports a player to a [`CmiLocation`], saving their previous location to `/back`.
pub fn teleport_with_back(state: &AdminState, uuid: Uuid, dest: &CmiLocation) -> Result<()> {
    if let Some(prev) = player_location(uuid) {
        state.record_back_location(uuid, &prev);
    }
    let abi_loc = resolve_abi_location(dest)
        .ok_or_else(|| Error::msg(format!("World '{}' is not loaded.", dest.world)))?;
    Player::new(uuid).move_to(&abi_loc)
}

/// Applies vanish visibility and tab-list listing across all online players for `target`.
pub fn sync_vanish_visibility(target: Uuid, vanished: bool) {
    let Ok(online) = Player::online() else {
        return;
    };
    for viewer in online {
        if viewer.uuid().to_u128() == target.to_u128() {
            continue;
        }
        let can_see = viewer
            .has_permission("adminsuite.command.vanish.see")
            .unwrap_or(false)
            || viewer.has_permission("adminsuite.admin").unwrap_or(false);
        let hidden = vanished && !can_see;
        let viewer_uuid = viewer.uuid();
        let _ = scheduler::run_on(Owner::of_entity(viewer_uuid), 0, move |ctx| {
            let _ = raw::players::set_entity_hidden(ctx, viewer_uuid, target, hidden);
            let _ = raw::client::tab_listed(viewer_uuid, target, !hidden);
            Ok(())
        });
    }
}

/// Hides all currently vanished players (entity & tab list) from a newly joined `viewer`.
pub fn hide_vanished_from_viewer(state: &AdminState, viewer: Uuid) {
    let p = Player::new(viewer);
    let can_see = p.has_permission("adminsuite.command.vanish.see").unwrap_or(false)
        || p.has_permission("adminsuite.admin").unwrap_or(false);
    if can_see {
        return;
    }
    let vanished_uuids: Vec<Uuid> = state
        .sessions
        .iter()
        .filter(|e| e.value().is_vanished && *e.key() != viewer.to_u128())
        .map(|e| Uuid::from_u128(*e.key()))
        .collect();
    if vanished_uuids.is_empty() {
        return;
    }
    let _ = scheduler::run_on(Owner::of_entity(viewer), 1, move |ctx| {
        for v in vanished_uuids {
            let _ = raw::players::set_entity_hidden(ctx, viewer, v, true);
            let _ = raw::client::tab_listed(viewer, v, false);
        }
        Ok(())
    });
}

/// Resolves a player's home limit from `Homes.yml` groups + `cmi.command.sethome.<N>` / `unlimited`.
#[must_use]
pub fn resolve_home_limit(state: &AdminState, uuid: Uuid) -> Option<usize> {
    let p = Player::new(uuid);
    if p.has_permission("adminsuite.command.sethome.unlimited")
        .unwrap_or(false)
        || p.has_permission("adminsuite.admin").unwrap_or(false)
    {
        return None;
    }
    let mut best = 1usize;
    let groups = state.config.read().homes.groups.clone();
    for (group, limit) in groups {
        let perm = format!("adminsuite.command.sethome.{group}");
        if p.has_permission(&perm).unwrap_or(false) && limit > best {
            best = limit;
        }
    }
    for n in [2usize, 3, 5, 10, 15, 20, 25, 50, 100] {
        let perm = format!("adminsuite.command.sethome.{n}");
        if p.has_permission(&perm).unwrap_or(false) && n > best {
            best = n;
        }
    }
    Some(best)
}

/// Registers all runtime event listeners for `adminsuite`.
pub fn register_listeners(load: &mut Load<AdminSuite, Concurrent>) -> Result<()> {
    // 1. Login ban enforcement
    load.on::<event::PlayerLogin>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            let now = now_ms();
            if let Some(ban_msg) = plugin.state.check_ban_on_login(ev.player(), ev.name(), now) {
                ev.set_message(&Text::legacy(&format!("&c{ban_msg}")));
                ev.cancel();
            }
            Ok(())
        })?;

    // 2. Player join: record LastLoginTime / Ips, load session, apply fly/vanish/mail notify
    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
        let uuid = ev.player();
        let name = ev.name();
        let _ = plugin
            .state
            .playerwarps
            .storage
            .update_owner_name(&format_uuid(uuid), name);
        let mut ip_addr: Option<String> = None;
        let _ = Player::new(uuid).client(|info| {
            // SAFETY: Host Str valid during callback.
            if let Ok(addr) = unsafe { read_str(info.address) }
                && !addr.is_empty()
            {
                ip_addr = Some(addr.to_owned());
            }
        });
        if let Ok(session) = plugin.state.on_join(uuid, name, ip_addr.as_deref()) {
            if session.is_flying {
                let _ = scheduler::run_on(Owner::of_entity(uuid), 0, move |pctx| {
                    let _ = pctx.player(uuid).set_may_fly(true);
                    Ok(())
                });
            }
            if session.is_vanished {
                ev.set_message(&Text::plain(""));
                sync_vanish_visibility(uuid, true);
                let _ = Player::new(uuid)
                    .send(Text::legacy("&7[&6AdminSuite&7] &eYou joined silently while vanished."));
            }
            hide_vanished_from_viewer(&plugin.state, uuid);

            // Notify unread mail
            if let Ok(Some(rec)) = plugin.state.storage.get_user_by_uuid(&format_uuid(uuid)) {
                let mail_count = rec.mail_list().len();
                if mail_count > 0 {
                    let _ = Player::new(uuid).send(Text::legacy(&format!(
                        "&7[&6Mail&7] &eYou have &6{mail_count} &eunread message(s). Use &6/mail read&e."
                    )));
                }
            }
        }
        crate::chatcolor::gui::on_player_join(&plugin.state.chatcolor, uuid);
        Ok(())
    })?;

    // 3. Player leave: persist LastLogoffTime, TotalPlayTime, LogOutLocation & clear GUIs
    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
        let uuid = ev.player();
        if plugin.state.is_vanished(uuid) {
            ev.set_message(&Text::plain(""));
        }
        let loc = player_location(uuid);
        plugin.state.homes_gui.clear_player(uuid);
        plugin.state.kits_gui.clear_player(uuid);
        plugin.state.admin_menus.close(uuid);
        plugin.state.playerwarps.gui.clear_player(uuid);
        plugin.state.playerwarps.teleports.clear_player(uuid);
        crate::chatcolor::gui::on_player_leave(&plugin.state.chatcolor, uuid);
        plugin.state.on_quit(uuid, loc.as_ref());
        Ok(())
    })?;

    // 4. Player death: persist DeathLocation for /dback
    load.on::<event::PlayerDeath>().handle(|plugin, _ctx, ev| {
        let uuid = ev.player();
        if let Some(loc) = player_location(uuid) {
            plugin.state.on_death(uuid, &loc);
        }
        Ok(())
    })?;

    // 5. Player move: cancel playerwarps warmup if moved + clear AFK on movement
    load.on::<event::PlayerMove>().handle(|plugin, _ctx, ev| {
        let from = ev.from();
        let to = ev.to();
        // Fast-path: skip pure head rotations / sub-block jitter so movement packets stay near zero-cost.
        let bx = to.pos.x.floor() as i32;
        let by = to.pos.y.floor() as i32;
        let bz = to.pos.z.floor() as i32;
        if bx == from.pos.x.floor() as i32
            && by == from.pos.y.floor() as i32
            && bz == from.pos.z.floor() as i32
            && from.world.index == to.world.index
            && from.world.generation == to.world.generation
        {
            return Ok(());
        }
        let uuid = ev.player();
        if plugin.state.playerwarps.teleports.check_movement(uuid, to.pos) {
            let bundle = plugin.state.playerwarps.bundle.read().clone();
            let _ = Player::new(uuid)
                .send(bundle.prefixed(&bundle.lang.get("errors.moved", &[])));
        }
        let moved_block = if let Some(mut s) = plugin.state.sessions.get_mut(&uuid.to_u128()) {
            let changed = s
                .last_pos
                .as_ref()
                .is_none_or(|(_, ox, oy, oz)| *ox != bx || *oy != by || *oz != bz);
            if changed {
                let w = world_name(to.world);
                s.last_pos = Some((w, bx, by, bz));
            }
            changed
        } else {
            false
        };
        if moved_block {
            let disable_on_move = plugin.state.config.read().afk.disable_on_move;
            if plugin.state.mark_activity(uuid, disable_on_move) {
                let name = plugin
                    .state
                    .sessions
                    .get(&uuid.to_u128())
                    .map(|s| s.username.clone())
                    .unwrap_or_default();
                let _ = soulshale_plugin::server::broadcast(Text::legacy(&format!(
                    "&6{name} &eis no longer AFK."
                )));
            }
        }
        Ok(())
    })?;

    // 6. Player chat: intercept GUI prompts first, then mute, chat filter, ignore list, AFK reset
    load.on::<event::PlayerChat>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            // Unified GUI chat prompt routing (Homes desc prompt -> PlayerWarps prompts)
            if plugin.state.homes_gui.on_chat(&plugin.state, ev) {
                return Ok(());
            }
            crate::playerwarps::gui::handle_chat_prompt(&plugin.state.playerwarps, ev);
            if ev.is_cancelled() {
                return Ok(());
            }

            let sender = ev.player();
            let sender_name = ev.name().to_owned();
            let now = now_ms();

            // Clear AFK on chat
            let disable_on_chat = plugin.state.config.read().afk.disable_on_chat;
            if plugin.state.mark_activity(sender, disable_on_chat) {
                let _ = soulshale_plugin::server::broadcast(Text::legacy(&format!(
                    "&6{sender_name} &eis no longer AFK."
                )));
            }

            // Mute check
            let active_mute = plugin
                .state
                .sessions
                .get(&sender.to_u128())
                .and_then(|s| s.mute.clone())
                .filter(|m| m.is_active(now));
            if let Some(mute) = active_mute {
                let rem = if mute.until_ms > now {
                    format_duration_ms(mute.until_ms - now)
                } else {
                    "permanent".to_owned()
                };
                let reason_part = if mute.reason.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", mute.reason)
                };
                let _ = Player::new(sender).send(Text::legacy(&format!(
                    "&cYou are muted ({rem}){reason_part}."
                )));
                ev.cancel();
                return Ok(());
            }

            // ChatFilter check
            let p = Player::new(sender);
            let bypass_all = p.has_permission("adminsuite.chatfilter.bypass").unwrap_or(false)
                || p.has_permission("adminsuite.admin").unwrap_or(false);
            let bypass_caps = p
                .has_permission("adminsuite.chatfilter.capbypass")
                .unwrap_or(false)
                || bypass_all;
            let original = ev.text().to_owned();
            let outcome = plugin.state.config.read().chat_filter.evaluate(
                &sender_name,
                &original,
                false,
                bypass_all,
                bypass_caps,
            );
            for alert in &outcome.staff_alerts {
                notify_staff("adminsuite.chatfilter.inform", alert);
            }
            match outcome.block_type {
                FilterBlockType::All => {
                    ev.cancel();
                    return Ok(());
                }
                FilterBlockType::Others => {
                    let recipients = ev.recipients().to_vec();
                    let receives = ev.receives();
                    for (idx, recip) in recipients.iter().enumerate() {
                        if recip.to_u128() != sender.to_u128()
                            && let Some(slot) = receives.get_mut(idx)
                        {
                            *slot = 0;
                        }
                    }
                }
                FilterBlockType::None => {
                    if outcome.message != original {
                        ev.set_text(&Text::plain(&outcome.message));
                    }
                }
            }

            // Ignore list filtering
            let recipients = ev.recipients().to_vec();
            let receives = ev.receives();
            for (idx, recip) in recipients.iter().enumerate() {
                if recip.to_u128() != sender.to_u128()
                    && plugin.state.is_ignoring(*recip, sender)
                    && let Some(slot) = receives.get_mut(idx)
                {
                    *slot = 0;
                }
            }

            // Integrated ChatColor2 formatting (single unified pass AFTER mute/filter/ignore!)
            crate::chatcolor::gui::apply_to_chat(&plugin.state.chatcolor, ev);

            Ok(())
        })?;

    // 7. Player command: reset AFK activity & block commands while jailed (except basics)
    load.on::<event::PlayerCommand>()
        .priority(Priority::NORMAL)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let uuid = ev.player();
            let disable_on_cmd = plugin.state.config.read().afk.disable_on_command;
            let _ = plugin.state.mark_activity(uuid, disable_on_cmd);
            let now = now_ms();
            let jailed = plugin
                .state
                .sessions
                .get(&uuid.to_u128())
                .is_some_and(|s| s.is_jailed(now));
            if jailed && !Player::new(uuid).has_permission("adminsuite.admin").unwrap_or(false) {
                let first = ev
                    .text()
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let allowed = plugin
                    .state
                    .config
                    .read()
                    .core
                    .jail_whitelisted_cmds
                    .contains(&first);
                if !allowed {
                    let _ = Player::new(uuid)
                        .send(Text::legacy("&cYou cannot use commands while jailed."));
                    ev.cancel();
                }
            }
            Ok(())
        })?;

    // 8. God mode & AFK damage protection
    load.on::<event::EntityDamage>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let victim = ev.entity();
            if plugin.state.is_god(victim) {
                ev.cancel();
                return Ok(());
            }
            if plugin.state.config.read().afk.prevent_damage && plugin.state.is_afk(victim) {
                ev.cancel();
            }
            Ok(())
        })?;

    // 9. Prevent vanished players from being tracked by non-bypass viewers
    load.on::<event::PlayerTrackEntity>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let target = ev.entity();
            if plugin.state.is_vanished(target) {
                let viewer = Player::new(ev.player());
                let can_see = viewer
                    .has_permission("adminsuite.command.vanish.see")
                    .unwrap_or(false)
                    || viewer.has_permission("adminsuite.admin").unwrap_or(false);
                if !can_see {
                    ev.cancel();
                }
            }
            Ok(())
        })?;

    // 10. Unified Chest GUI routing (Admin menus -> Homes GUI -> Kits GUI -> PlayerWarps 9 GUIs)
    load.on::<event::InventoryClick>().handle(|plugin, ctx, ev| {
        let st = &plugin.state;
        if (ev.flags() & soulshale_plugin::abi::events::menu_flag::PLUGIN) != 0
            && let Some(session) = st.admin_menus.get_cloned(ev.player())
            && session.menu_type == ev.menu_type()
        {
            if session.data == crate::state::AdminMenuKind::InvSee {
                ev.cancel();
            }
            return Ok(());
        }
        if crate::chatcolor::gui::handle_inventory_click(&st.chatcolor, ev) {
            return Ok(());
        }
        match st.homes_gui.on_click(st, ctx, ev) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(err) if err.code() == soulshale_plugin::ErrorCode::WrongOwner => {
                soulshale_plugin::warn!("adminsuite: ignored WrongOwner in homes InventoryClick: {err}");
                return Ok(());
            }
            Err(err) => return Err(err),
        }
        match st.kits_gui.on_click(st, ctx, ev) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(err) if err.code() == soulshale_plugin::ErrorCode::WrongOwner => {
                soulshale_plugin::warn!("adminsuite: ignored WrongOwner in kits InventoryClick: {err}");
                return Ok(());
            }
            Err(err) => return Err(err),
        }
        match crate::playerwarps::gui::handle_inventory_click(&st.playerwarps, ctx, ev) {
            Ok(()) => Ok(()),
            Err(err) if err.code() == soulshale_plugin::ErrorCode::WrongOwner => {
                soulshale_plugin::warn!("adminsuite: ignored WrongOwner in playerwarps InventoryClick: {err}");
                Ok(())
            }
            Err(err) => Err(err),
        }
    })?;
    load.on::<event::InventoryDrag>().handle(|plugin, _ctx, ev| {
        if (ev.flags() & soulshale_plugin::abi::events::menu_flag::PLUGIN) != 0
            && let Some(session) = plugin.state.admin_menus.get_cloned(ev.player())
            && session.menu_type == ev.menu_type()
        {
            if session.data == crate::state::AdminMenuKind::InvSee {
                ev.cancel();
            }
            return Ok(());
        }
        if crate::chatcolor::gui::handle_inventory_drag(&plugin.state.chatcolor, ev) {
            return Ok(());
        }
        if plugin.state.homes_gui.on_drag(ev) {
            return Ok(());
        }
        if plugin.state.kits_gui.on_drag(ev) {
            return Ok(());
        }
        crate::playerwarps::gui::handle_inventory_drag(&plugin.state.playerwarps, ev);
        Ok(())
    })?;
    load.on::<event::InventoryClose>().skip_own().handle(|plugin, ctx, ev| {
        let viewer = ev.player();
        if let Some(session) = plugin.state.admin_menus.close_if_container(viewer, ev.container())
            && session.data == crate::state::AdminMenuKind::EnderChest
        {
            let menu = ctx.player(viewer).menu();
            let ent = ctx.entity(viewer);
            for i in 0..27u32 {
                if let Ok(stack) = menu.slot(i) {
                    let _ = ent.set_slot(&format!("enderchest.{i}"), &stack);
                }
            }
        }
        crate::chatcolor::gui::handle_inventory_close(&plugin.state.chatcolor, ev);
        plugin.state.homes_gui.on_close(ev);
        plugin.state.kits_gui.on_close(ev);
        crate::playerwarps::gui::handle_inventory_close(&plugin.state.playerwarps, ev);
        Ok(())
    })?;

    Ok(())
}

/// Starts periodic background tasks: auto-AFK sweeper, hologram placeholder refresh,
/// and automatic rankup eligibility sweeper.
pub fn start_afk_scheduler(state: Arc<AdminState>) -> Result<scheduler::TaskId> {
    let check_ticks = state
        .config
        .read()
        .afk
        .check_interval_secs
        .max(5)
        .saturating_mul(20);
    scheduler::every(Owner::Global, check_ticks, check_ticks, move |_ctx| {
        let now = now_ms();
        let newly_afk = state.sweep_auto_afk(now);
        for uuid in newly_afk {
            let name = state
                .sessions
                .get(&uuid.to_u128())
                .map(|s| s.username.clone())
                .unwrap_or_else(|| "Player".to_owned());
            let _ = soulshale_plugin::server::broadcast(Text::legacy(&format!(
                "&6{name} &eis now AFK."
            )));
        }

        // Refresh hologram placeholders
        state.holograms.refresh_all();

        // Auto-rankup check for online players
        sweep_auto_rankups(&state, now);
        Ok(())
    })
}

fn sweep_auto_rankups(state: &AdminState, now: i64) {
    let online: Vec<(Uuid, String, Option<String>, i64)> = state
        .sessions
        .iter()
        .map(|e| {
            let u = Uuid::from_u128(*e.key());
            let s = e.value();
            (u, s.username.clone(), s.rank.clone(), s.live_playtime_ms(now) / 1_000)
        })
        .collect();
    if online.is_empty() {
        return;
    }
    let reg = state.ranks.read().clone();
    for (uuid, username, cur_rank, playtime_secs) in online {
        let nexts = reg.next_ranks_for(cur_rank.as_deref());
        // Only auto-rankup if there is a single eligible auto-rankup target without confirmation
        let mut eligible_auto = Vec::new();
        let balance = soulshale_plugin::services::Economy::balance(uuid, "").unwrap_or(0.0);
        let p = Player::new(uuid);
        let ctx = crate::ranks::PlayerRankContext {
            current_rank: cur_rank.clone(),
            playtime_secs,
            balance,
            xp_levels: 0,
            votes: 0,
            permissions: Vec::new(),
        };
        for candidate in nexts {
            if !candidate.auto_rankup || candidate.confirmation || candidate.exp_cost > 0 {
                continue;
            }
            if let Some(check) = reg.check_eligibility(&ctx, &candidate.name, |node| {
                p.has_permission(node).unwrap_or(false)
            }) && check.eligible
            {
                eligible_auto.push(candidate.clone());
            }
        }
        if eligible_auto.len() == 1 {
            let target = &eligible_auto[0];
            if target.money_cost > 0.0 {
                if !target.money_cost.is_finite() {
                    continue;
                }
                match soulshale_plugin::services::Economy::withdraw(uuid, "", target.money_cost) {
                    Ok(out) if out.is_done() => {}
                    _ => continue,
                }
            }
            if state.set_rank(uuid, &username, &target.name).is_ok() {
                run_rankup_commands(&target.commands, &username, &target.display_name);
            }
        }
    }
}

/// Executes CMI rankup commands (`broadcast!`, `msg!`, console commands).
pub fn run_rankup_commands(commands: &[String], username: &str, display_name: &str) {
    for raw in commands {
        let rendered = raw
            .replace("[playerName]", username)
            .replace("[playerDisplayName]", display_name);
        let trimmed = rendered.trim();
        if let Some(rest) = trimmed.strip_prefix("broadcast!") {
            let _ = soulshale_plugin::server::broadcast(Text::legacy(rest.trim()));
        } else if let Some(rest) = trimmed.strip_prefix("msg!") {
            if let Some((t, m)) = rest.trim().split_once(char::is_whitespace)
                && let Ok(p) = Player::find(t)
            {
                let _ = p.send(Text::legacy(m.trim()));
            }
        } else if !trimmed.is_empty() {
            let _ = soulshale_plugin::run_console(trimmed);
        }
    }
}

/// Sends a legacy-colored alert message to all online staff with `perm` or `cmi.admin`.
pub fn notify_staff(perm: &str, legacy_msg: &str) {
    let Ok(online) = Player::online() else {
        return;
    };
    let text = Text::legacy(legacy_msg);
    for p in online {
        if p.has_permission(perm).unwrap_or(false) || p.has_permission("adminsuite.admin").unwrap_or(false)
        {
            let _ = p.send(text.clone());
        }
    }
}

/// Computes highest safe Y coordinate at `(x, z)` in `world` using chunk heightmap.
pub fn find_top_y(ctx: &Ctx<'_>, world: WorldHandle, x: i32, z: i32) -> Option<i32> {
    let cx = x.div_euclid(16);
    let cz = z.div_euclid(16);
    let lx = x.rem_euclid(16) as usize;
    let lz = z.rem_euclid(16) as usize;
    let mut heights = [0i32; 256];
    raw::blocks::heights(
        ctx,
        world,
        cx,
        cz,
        soulshale_plugin::abi::blocks::heightmap::MOTION_BLOCKING,
        &mut heights,
    )
    .ok()?;
    let idx = lz * 16 + lx;
    heights.get(idx).copied()
}

/// Builds a [`CmiLocation`] for `/top` from current player position + heightmap.
pub fn compute_top_location(ctx: &Ctx<'_>, uuid: Uuid) -> Option<CmiLocation> {
    let pos = Player::new(uuid).position().ok()?;
    let bx = pos.pos.x.floor() as i32;
    let bz = pos.pos.z.floor() as i32;
    let top_y = find_top_y(ctx, pos.world, bx, bz)?;
    Some(CmiLocation {
        world: world_name(pos.world),
        x: f64::from(bx) + 0.5,
        y: f64::from(top_y),
        z: f64::from(bz) + 0.5,
        pitch: pos.pitch,
        yaw: pos.yaw,
    })
}

/// Convenience helper for spawning a safe location at world spawn.
pub fn world_spawn_location(ctx: &Ctx<'_>, world: WorldHandle) -> Option<Location> {
    raw::worlds::spawn(ctx, world).ok()
}

/// Helper to build an ABI [`Vec3`].
#[must_use]
pub const fn vec3(x: f64, y: f64, z: f64) -> Vec3 {
    Vec3 { x, y, z }
}
