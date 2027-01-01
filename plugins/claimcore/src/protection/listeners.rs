//! Comprehensive event listeners enforcing claims, flags, border titles, combat borders,
//! boundary violation alerts, mythic/pet compatibility, and shovel/stick tools.

use std::sync::Arc;

use chrono::Utc;
use soulshale_plugin::abi::events::{interact, menu_flag, teleport_cause};
use soulshale_plugin::prelude::*;
use soulshale_plugin::BlockState;
use soulshale_plugin::services::{Action, Protection};

use crate::compat::{self, mythic_pets};
use crate::flags;
use crate::model::TrustLevel;
use crate::protection::combat_border::compute_pushback_target;
use crate::protection::evaluate_access;
use crate::state::ClaimCoreState;
use crate::tools;
use crate::{ClaimCorePlugin, PERM_ADMIN, PERM_BYPASS};

/// Registers every gameplay and UI event listener for `claimcore`.
pub fn register_all(load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>) -> Result<()> {
    register_block_listeners(load)?;
    register_entity_and_world_listeners(load)?;
    register_player_listeners(load)?;
    Ok(())
}

fn register_block_listeners(
    load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.on::<event::BlockBreak>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let player = ev.player();
            let idx = st.index();
            let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z).map(Arc::as_ref) else {
                return Ok(());
            };
            let ignoring = st.ignoring_claims.contains(&player.to_u128())
                || Player::new(player).has_permission(PERM_BYPASS).unwrap_or(false);
            let pu = ClaimCoreState::uuid_str(player);
            if evaluate_access(&idx, Some(claim), &world, Some(&pu), ignoring, Action::Break, None, None)
                == Protection::Deny
            {
                ev.cancel();
                let owner = owner_label(st, claim);
                let _ = Player::new(player)
                    .send(Text::mini(&st.tr("protection.denied_build", &[("owner", &owner)])));
            }
            Ok(())
        })?;

    load.on::<event::BlockPlace>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let player = ev.player();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z).map(Arc::as_ref) {
                let ignoring = st.ignoring_claims.contains(&player.to_u128())
                    || Player::new(player).has_permission(PERM_BYPASS).unwrap_or(false);
                let pu = ClaimCoreState::uuid_str(player);
                if evaluate_access(&idx, Some(claim), &world, Some(&pu), ignoring, Action::Place, None, None)
                    == Protection::Deny
                {
                    ev.cancel();
                    let owner = owner_label(st, claim);
                    let _ = Player::new(player)
                        .send(Text::mini(&st.tr("protection.denied_build", &[("owner", &owner)])));
                }
                return Ok(());
            }

            // Auto-chest claim for first-time players placing a chest in wilderness.
            let cfg = st.config.read().clone();
            if cfg.claims.auto_chest_claim_enabled {
                let kind = BlockState(ev.state()).kind().and_then(|k| k.name()).unwrap_or_default();
                if kind == "minecraft:chest" || kind == "minecraft:trapped_chest" {
                    let u = ClaimCoreState::uuid_str(player);
                    if idx.claims_by_owner(&u).is_empty() {
                        let r = cfg.claims.auto_chest_claim_radius.max(2);
                        let bounds = crate::geometry::ClaimBounds::rect_2d(
                            pos.x - r,
                            pos.z - r,
                            pos.x + r,
                            pos.z + r,
                        );
                        let name = Player::new(player).name().unwrap_or_else(|_| "Player".to_owned());
                        if let Ok(c) = st.create_claim(
                            Some((player, &name)),
                            &world,
                            None,
                            crate::model::ClaimType::Basic,
                            bounds,
                            None,
                            false,
                        ) {
                            let id_s = c.id.to_string();
                            let sz_s = c.bounds.size_label();
                            let _ = Player::new(player).send(Text::mini(&st.tr(
                                "claims.created_auto",
                                &[("id", &id_s), ("size", &sz_s)],
                            )));
                        }
                    }
                }
            }
            Ok(())
        })?;

    load.on::<event::BlockPiston>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let idx = st.index();
            let src_pos = ev.pos();
            let src_id = idx.claim_at(&world, src_pos.x, src_pos.y, src_pos.z).map(|c| c.id);
            let moved = ev.moved();
            for &bp in moved {
                if let Some(target) = idx.claim_at(&world, bp.x, bp.y, bp.z)
                    && Some(target.id) != src_id
                    && !flags::resolve_flag(&idx, Some(target), &world, "piston-cross-border").as_bool()
                {
                    ev.cancel();
                    maybe_alert(st, &world, "piston", target, bp.x, bp.y, bp.z);
                    return Ok(());
                }
            }
            Ok(())
        })?;

    load.on::<event::BlockFluidFlow>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let idx = st.index();
            let from = ev.from();
            let to = ev.pos();
            let src_id = idx.claim_at(&world, from.x, from.y, from.z).map(|c| c.id);
            if let Some(target) = idx.claim_at(&world, to.x, to.y, to.z)
                && Some(target.id) != src_id
                && !flags::resolve_flag(&idx, Some(target), &world, "fluid-flow").as_bool()
            {
                ev.cancel();
                maybe_alert(st, &world, "fluid", target, to.x, to.y, to.z);
            }
            Ok(())
        })?;

    load.on::<event::BlockIgnite>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z) {
                let player = ev.player();
                if !player.is_nil() {
                    let pu = ClaimCoreState::uuid_str(player);
                    if !st.has_trust(player, claim, TrustLevel::Builder) && !claim.is_owner(&pu) {
                        ev.cancel();
                    }
                } else if !flags::resolve_flag(&idx, Some(claim), &world, "fire-spread").as_bool() {
                    ev.cancel();
                    maybe_alert(st, &world, "fire", claim, pos.x, pos.y, pos.z);
                }
            } else if st.config.read().world_rule(&world).wilderness_fire_block {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockBurn>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "fire-block-damage").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockSpread>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "block-spread").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockGrow>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "block-growth").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::StructureGrow>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "structure-growth").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::LeavesDecay>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "leaf-decay").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockFade>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "block-fade").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockForm>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z) {
                let kind = BlockState(ev.new_state()).kind().and_then(|k| k.name()).unwrap_or_default();
                let snow_blocked = kind.contains("snow")
                    && !flags::resolve_flag(&idx, Some(claim), &world, "snow-form").as_bool();
                let ice_blocked = kind.contains("ice")
                    && !flags::resolve_flag(&idx, Some(claim), &world, "ice-form").as_bool();
                if snow_blocked || ice_blocked {
                    ev.cancel();
                }
            }
            Ok(())
        })?;

    load.on::<event::MoistureChange>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !flags::resolve_flag(&idx, Some(claim), &world, "soil-dry").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::SignChange>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let player = ev.player();
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !st.has_trust(player, claim, TrustLevel::Builder)
                && !flags::resolve_flag(&idx, Some(claim), &world, "sign-edit").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::BlockFertilize>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let pos = ev.pos();
            let player = ev.player();
            let idx = st.index();
            if !player.is_nil()
                && let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z)
                && !st.has_trust(player, claim, TrustLevel::Builder)
            {
                ev.cancel();
            }
            Ok(())
        })?;

    Ok(())
}

fn register_entity_and_world_listeners(
    load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.on::<event::EntityExplode>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let idx = st.index();
            let surface_y = st.config.read().world_rule(&world).surface_block_level;
            let blocks = ev.blocks();
            let mut keep_flags = Vec::with_capacity(blocks.len());
            for &bp in blocks {
                let deny = if let Some(claim) = idx.claim_at(&world, bp.x, bp.y, bp.z) {
                    !flags::resolve_flag(&idx, Some(claim), &world, "explosions").as_bool()
                        || (bp.y >= surface_y
                            && !flags::resolve_flag(&idx, Some(claim), &world, "tnt-explosion").as_bool())
                } else {
                    false
                };
                keep_flags.push(deny);
            }
            let destroy = ev.destroy();
            for (d, deny) in destroy.iter_mut().zip(keep_flags) {
                if deny {
                    *d = 0;
                }
            }
            Ok(())
        })?;

    load.on::<event::EntityDamage>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let world = st.world_name(ev.world());
            let victim = ev.entity();
            let Ok(loc) = Player::new(victim).position() else {
                return Ok(());
            };
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            let attacker = ev.attacker();
            let dmg_type = Key::from_raw(ev.damage_type()).name().unwrap_or_default();
            if dmg_type.contains("fall")
                && !flags::resolve_flag(&idx, Some(claim), &world, "fall-damage").as_bool()
            {
                ev.cancel();
                return Ok(());
            }
            if (dmg_type.contains("fire") || dmg_type.contains("lava"))
                && !flags::resolve_flag(&idx, Some(claim), &world, "fire-damage").as_bool()
            {
                ev.cancel();
                return Ok(());
            }
            if !flags::resolve_flag(&idx, Some(claim), &world, "player-damage").as_bool() {
                ev.cancel();
                return Ok(());
            }
            if !attacker.is_nil() {
                // Check if both are players (PvP)
                if Player::new(attacker).info().is_ok()
                    && !flags::resolve_flag(&idx, Some(claim), &world, "pvp").as_bool()
                {
                    let att_u = ClaimCoreState::uuid_str(attacker);
                    let vic_u = ClaimCoreState::uuid_str(victim);
                    if !claim.pvp_trusted.contains(&att_u) || !claim.pvp_trusted.contains(&vic_u) {
                        ev.cancel();
                    }
                }
            }
            Ok(())
        })?;

    load.on::<event::PreCreatureSpawn>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let at = ev.at();
            let world = st.world_name(at.world);
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    at.pos.x.floor() as i32,
                    at.pos.y.floor() as i32,
                    at.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            if flags::resolve_flag(&idx, Some(claim), &world, "no-mob-spawns").as_bool() {
                ev.cancel();
                return Ok(());
            }
            let kind = Key::from_raw(ev.kind()).name().unwrap_or_default();
            let blocked = flags::resolve_flag(&idx, Some(claim), &world, "no-mob-spawns-type").value;
            if !blocked.is_empty() && flags::list_contains(&blocked, &kind) {
                ev.cancel();
                return Ok(());
            }
            if is_hostile_mob(&kind)
                && flags::resolve_flag(&idx, Some(claim), &world, "no-monster-spawns").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    Ok(())
}

fn register_player_listeners(
    load: &mut Load<ClaimCorePlugin, soulshale_plugin::Concurrent>,
) -> Result<()> {
    load.on::<event::PlayerJoin>().handle(|plugin, _ctx, ev| {
        let st = &plugin.state;
        let p = ev.player();
        let name = ev.name().to_owned();
        let mut acc = st.ensure_account(p, &name);
        acc.last_name = name;
        acc.last_seen_ms = Utc::now().timestamp_millis();
        let cfg = st.config.read().clone();
        let show_onboarding = cfg.claims.onboarding_enabled && !acc.onboarding_seen;
        if show_onboarding {
            acc.onboarding_seen = true;
        }
        let _ = st.update_account(p, acc);

        if show_onboarding {
            let st_arc = Arc::clone(st);
            let delay_ticks = cfg.claims.onboarding_delay_secs.saturating_mul(20);
            let _ = scheduler::run_on(Owner::of_entity(p), delay_ticks, move |_ctx| {
                let rem = st_arc.remaining_blocks(p, "");
                let rem_s = rem.to_string();
                let _ = Player::new(p)
                    .send(Text::mini(&st_arc.tr("onboarding.message", &[("blocks", &rem_s)])));
                Ok(())
            });
        }
        Ok(())
    })?;

    load.on::<event::PlayerLeave>().handle(|plugin, _ctx, ev| {
        let st = &plugin.state;
        let p = ev.player();
        let key = p.to_u128();
        st.last_move_pos.remove(&key);
        st.selections.remove(&key);
        st.chat_prompts.remove(&key);
        st.pending_confirms.remove(&key);
        st.border_tracker.remove_player(p);
        st.combat_border.remove_player(p);
        plugin.gui.clear_player(p);
        Ok(())
    })?;

    load.on::<event::PlayerMove>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let from = ev.from();
            let to = ev.to();
            let bx = to.pos.x.floor() as i32;
            let by = to.pos.y.floor() as i32;
            let bz = to.pos.z.floor() as i32;
            let fbx = from.pos.x.floor() as i32;
            let fby = from.pos.y.floor() as i32;
            let fbz = from.pos.z.floor() as i32;
            if bx == fbx && by == fby && bz == fbz {
                return Ok(());
            }

            let player = ev.player();
            let world = st.world_name(to.world);
            let idx = st.index();
            let target_claim = idx.claim_at(&world, bx, by, bz).map(Arc::as_ref);
            let target_id = target_claim.map(|c| c.id);
            let Some((prev_id, next_id)) =
                st.border_tracker.check_transition(player, bx, by, bz, target_id)
            else {
                return Ok(());
            };

            let pu = ClaimCoreState::uuid_str(player);
            let ignoring = st.ignoring_claims.contains(&player.to_u128())
                || Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false);

            // Prevent combat-tagged player from fleeing into a non-PvP safe claim.
            let cfg = st.config.read().clone();
            if cfg.combat_border.enabled
                && cfg.integrations.pvpcontrol_enabled
                && let Some(c) = target_claim
                && !ignoring
                && !flags::resolve_flag(&idx, Some(c), &world, "pvp").as_bool()
                && flags::resolve_flag(&idx, Some(c), &world, "combat-border").as_bool()
                && compat::is_in_combat(player)
            {
                let (px, pz) = compute_pushback_target(
                    from.pos.x,
                    from.pos.z,
                    to.pos.x,
                    to.pos.z,
                    cfg.combat_border.pushback_strength,
                );
                let mut back = from;
                back.pos.x = px;
                back.pos.z = pz;
                ev.set_to(back);
                if st.combat_border.should_warn(
                    player,
                    Utc::now().timestamp_millis(),
                    cfg.combat_border.warn_cooldown_ms,
                ) {
                    let _ = Player::new(player)
                        .action_bar(Text::mini(&st.tr_raw("protection.combat_border")));
                }
                return Ok(());
            }

            // Enforce no-exit on previous claim.
            if let Some(pid) = prev_id
                && let Some(prev_c) = idx.claims.get(&pid)
                && !ignoring
                && !prev_c.is_owner(&pu)
                && !st.has_trust(player, prev_c, TrustLevel::Accessor)
                && flags::resolve_flag(&idx, Some(prev_c), &world, "no-exit").as_bool()
            {
                ev.set_to(from);
                return Ok(());
            }

            // Enforce no-enter / deny / no-enter-player on next claim.
            if let Some(c) = target_claim
                && !ignoring
                && !c.is_owner(&pu)
            {
                let pname = Player::new(player).name().unwrap_or_default();
                let blocked_list =
                    flags::resolve_flag(&idx, Some(c), &world, "no-enter-player").value;
                let denied_entry = c.is_denied(&pu)
                    || (!blocked_list.is_empty() && flags::list_contains(&blocked_list, &pname))
                    || (flags::resolve_flag(&idx, Some(c), &world, "no-enter").as_bool()
                        && !st.has_trust(player, c, TrustLevel::Accessor));
                if denied_entry {
                    ev.set_to(from);
                    let cname = c.display_name();
                    let _ = Player::new(player).action_bar(Text::mini(
                        &st.tr("protection.denied_enter", &[("name", &cname)]),
                    ));
                    return Ok(());
                }
            }

            // Emit enter/exit titles, actionbars & custom messages.
            let acc = st.ensure_account(player, "");
            if acc.border_titles_enabled {
                if let Some(nid) = next_id
                    && let Some(c) = idx.claims.get(&nid)
                {
                    let cname = c.display_name();
                    let owner = owner_label(st, c);
                    let custom_title = flags::resolve_flag(&idx, Some(c), &world, "enter-title").value;
                    let custom_ab = flags::resolve_flag(&idx, Some(c), &world, "enter-actionbar").value;
                    let custom_msg = flags::resolve_flag(&idx, Some(c), &world, "enter-message").value;
                    let title_s = if custom_title.is_empty() {
                        st.tr("border.enter_title", &[("name", &cname)])
                    } else {
                        custom_title
                    };
                    let sub_s = st.tr(
                        "border.enter_subtitle",
                        &[("owner", &owner), ("type", c.claim_type.as_str())],
                    );
                    let _ = Player::new(player)
                        .title(&Text::mini(&title_s), &Text::mini(&sub_s), 5, 35, 10);
                    let ab_s = if custom_ab.is_empty() {
                        st.tr("border.enter_actionbar", &[("name", &cname), ("owner", &owner)])
                    } else {
                        custom_ab
                    };
                    let _ = Player::new(player).action_bar(Text::mini(&ab_s));
                    if !custom_msg.is_empty() {
                        let _ = Player::new(player).send(Text::mini(&custom_msg));
                    }
                    if flags::resolve_flag(&idx, Some(c), &world, "notify-enter").as_bool()
                        && let Some(ref ou_s) = c.owner_uuid
                        && let Ok(ou) = uuid::Uuid::parse_str(ou_s)
                    {
                        let p_abi = Uuid::from_u128(ou.as_u128());
                        let pname = Player::new(player).name().unwrap_or_default();
                        let _ = Player::new(p_abi).action_bar(Text::mini(&format!(
                            "<yellow>{pname}</yellow> <gray>-> #{}</gray>",
                            c.id
                        )));
                    }
                } else if prev_id.is_some() {
                    let wild = st.tr_raw("common.wilderness");
                    let _ = Player::new(player).action_bar(Text::mini(
                        &st.tr("border.exit_actionbar", &[("wilderness", &wild)]),
                    ));
                }
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteract>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let action = ev.action();
            let player = ev.player();
            let pos = ev.pos();
            let world = st.world_name(ev.world());
            let held = ev.item().kind().and_then(|k| k.name()).unwrap_or_default();

            let cfg = st.config.read().clone();
            if action == interact::USE_ON_BLOCK || action == interact::LEFT_CLICK_BLOCK {
                if held.eq_ignore_ascii_case(&cfg.tools.inspect_tool_item) {
                    ev.cancel();
                    tools::handle_inspect_stick(st, player, &world, pos.x, pos.y, pos.z);
                    return Ok(());
                }
                if held.eq_ignore_ascii_case(&cfg.tools.create_tool_item) {
                    ev.cancel();
                    tools::handle_golden_shovel(st, player, &world, pos.x, pos.y, pos.z);
                    return Ok(());
                }
            }

            if action == interact::USE_ON_BLOCK {
                let idx = st.index();
                if let Some(claim) = idx.claim_at(&world, pos.x, pos.y, pos.z).map(Arc::as_ref) {
                    let ignoring = st.ignoring_claims.contains(&player.to_u128())
                        || Player::new(player).has_permission(PERM_BYPASS).unwrap_or(false);
                    let pu = ClaimCoreState::uuid_str(player);
                    let kind = BlockState(ev.state()).kind().and_then(|k| k.name()).unwrap_or_default();
                    if evaluate_access(
                        &idx,
                        Some(claim),
                        &world,
                        Some(&pu),
                        ignoring,
                        Action::Interact,
                        None,
                        Some(&kind),
                    ) == Protection::Deny
                    {
                        ev.cancel();
                        let owner = owner_label(st, claim);
                        let _ = Player::new(player).send(Text::mini(
                            &st.tr("protection.denied_container", &[("owner", &owner)]),
                        ));
                    }
                }
            }
            Ok(())
        })?;

    load.on::<event::PlayerInteractEntity>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            let target = ev.entity();
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            let pet_owner = if st.config.read().integrations.mcpets_protect_pets {
                mythic_pets::get_mob_owner(target).map(ClaimCoreState::uuid_str)
            } else {
                None
            };
            let pu = ClaimCoreState::uuid_str(player);
            if let Some(ref po) = pet_owner {
                if po.eq_ignore_ascii_case(&pu) {
                    return Ok(());
                }
                if !flags::resolve_flag(&idx, Some(claim), &world, "pet-mount-visitors").as_bool() {
                    ev.cancel();
                    let owner = owner_label(st, claim);
                    let _ = Player::new(player).send(Text::mini(
                        &st.tr("protection.denied_entity", &[("owner", &owner)]),
                    ));
                }
                return Ok(());
            }
            let ignoring = st.ignoring_claims.contains(&player.to_u128())
                || Player::new(player).has_permission(PERM_BYPASS).unwrap_or(false);
            if !ignoring && !claim.is_owner(&pu) && !st.has_trust(player, claim, TrustLevel::Container) {
                ev.cancel();
                let owner = owner_label(st, claim);
                let _ = Player::new(player).send(Text::mini(
                    &st.tr("protection.denied_entity", &[("owner", &owner)]),
                ));
            }
            Ok(())
        })?;

    load.on::<event::PlayerAttackEntity>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            let target = ev.entity();
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            let pet_owner = if st.config.read().integrations.mcpets_protect_pets {
                mythic_pets::get_mob_owner(target).map(ClaimCoreState::uuid_str)
            } else {
                None
            };
            let ignoring = st.ignoring_claims.contains(&player.to_u128())
                || Player::new(player).has_permission(PERM_BYPASS).unwrap_or(false);
            let pu = ClaimCoreState::uuid_str(player);
            if evaluate_access(
                &idx,
                Some(claim),
                &world,
                Some(&pu),
                ignoring,
                Action::Damage(target),
                pet_owner.as_deref(),
                None,
            ) == Protection::Deny
            {
                ev.cancel();
                let owner = owner_label(st, claim);
                let _ = Player::new(player).send(Text::mini(
                    &st.tr("protection.denied_entity", &[("owner", &owner)]),
                ));
            }
            Ok(())
        })?;

    load.on::<event::PlayerCommand>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            if Player::new(player).has_permission(PERM_ADMIN).unwrap_or(false) {
                return Ok(());
            }
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            let pu = ClaimCoreState::uuid_str(player);
            if claim.is_owner(&pu) {
                return Ok(());
            }
            let bl = flags::resolve_flag(&idx, Some(claim), &world, "command-blacklist").value;
            let wl = flags::resolve_flag(&idx, Some(claim), &world, "command-whitelist").value;
            if !flags::is_command_allowed(ev.text(), &bl, &wl) {
                ev.cancel();
                let cname = claim.display_name();
                let _ = Player::new(player).send(Text::mini(
                    &st.tr("protection.denied_command", &[("name", &cname)]),
                ));
            }
            Ok(())
        })?;

    load.on::<event::PlayerTeleport>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let to = ev.to();
            let world = st.world_name(to.world);
            let idx = st.index();
            let Some(claim) = idx
                .claim_at(
                    &world,
                    to.pos.x.floor() as i32,
                    to.pos.y.floor() as i32,
                    to.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
            else {
                return Ok(());
            };
            let player = ev.player();
            if st.has_trust(player, claim, TrustLevel::Accessor) {
                return Ok(());
            }
            let cause = ev.cause();
            if cause == teleport_cause::ENDER_PEARL
                && flags::resolve_flag(&idx, Some(claim), &world, "no-enderpearl").as_bool()
            {
                ev.cancel();
                let _ = Player::new(player).send(Text::mini(&st.tr_raw("protection.denied_pearl")));
            }
            Ok(())
        })?;

    load.on::<event::PlayerDeath>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let bx = loc.pos.x.floor() as i32;
            let by = loc.pos.y.floor() as i32;
            let bz = loc.pos.z.floor() as i32;
            let idx = st.index();
            if let Some(claim) = idx.claim_at(&world, bx, by, bz) {
                if flags::resolve_flag(&idx, Some(claim), &world, "keep-inventory").as_bool() {
                    ev.set_keep_inventory(true);
                }
                if flags::resolve_flag(&idx, Some(claim), &world, "keep-level").as_bool() {
                    ev.set_level_fate(1);
                }
            }
            if !ev.keep_inventory() {
                st.add_pending_drop(&world, bx, by, bz, player);
            }
            Ok(())
        })?;

    load.on::<event::PlayerDropItem>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let idx = st.index();
            if let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
                && !st.has_trust(player, claim, TrustLevel::Builder)
                && flags::resolve_flag(&idx, Some(claim), &world, "no-item-drop").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::PlayerFoodLevelChange>()
        .priority(Priority::HIGH)
        .ignore_cancelled()
        .handle(|plugin, _ctx, ev| {
            let st = &plugin.state;
            let player = ev.player();
            let Ok(loc) = Player::new(player).position() else {
                return Ok(());
            };
            let world = st.world_name(loc.world);
            let idx = st.index();
            if let Some(claim) = idx
                .claim_at(
                    &world,
                    loc.pos.x.floor() as i32,
                    loc.pos.y.floor() as i32,
                    loc.pos.z.floor() as i32,
                )
                .map(Arc::as_ref)
                && flags::resolve_flag(&idx, Some(claim), &world, "no-hunger").as_bool()
            {
                ev.cancel();
            }
            Ok(())
        })?;

    load.on::<event::InventoryClick>()
        .priority(Priority::HIGH)
        .handle(|plugin, ctx, ev| {
            if ev.flags() & menu_flag::PLUGIN != 0 {
                let _ = plugin.gui.on_click(&plugin.state, ctx, ev)?;
            }
            Ok(())
        })?;

    load.on::<event::InventoryDrag>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            if ev.flags() & menu_flag::PLUGIN != 0 {
                let _ = plugin.gui.on_drag(ev);
            }
            Ok(())
        })?;

    load.on::<event::InventoryClose>().handle(|plugin, _ctx, ev| {
        plugin.gui.on_close(ev);
        Ok(())
    })?;

    load.on::<event::PlayerChat>()
        .priority(Priority::HIGH)
        .handle(|plugin, _ctx, ev| {
            let _ = plugin.gui.on_chat(&plugin.state, ev);
            Ok(())
        })?;

    Ok(())
}

fn owner_label(st: &ClaimCoreState, claim: &crate::model::Claim) -> String {
    if claim.is_admin() {
        st.tr_raw("common.admin_owner")
    } else {
        claim.owner_name.clone()
    }
}

fn maybe_alert(
    st: &ClaimCoreState,
    world: &str,
    kind: &str,
    claim: &crate::model::Claim,
    x: i32,
    y: i32,
    z: i32,
) {
    let cfg = st.config.read().alerts.clone();
    if !cfg.enabled {
        return;
    }
    let idx = st.index();
    if !flags::resolve_flag(&idx, Some(claim), world, "alerts").as_bool() {
        return;
    }
    let now = Utc::now().timestamp_millis();
    if !st.alerts.should_alert(
        world,
        kind,
        claim.id,
        x,
        y,
        z,
        now,
        cfg.window_ms,
        cfg.same_claim_radius,
        cfg.cross_claim_radius,
    ) {
        return;
    }
    if let Some(ref ou_s) = claim.owner_uuid
        && let Ok(ou) = uuid::Uuid::parse_str(ou_s)
    {
        let p = Player::new(Uuid::from_u128(ou.as_u128()));
        let id_s = claim.id.to_string();
        let xs = x.to_string();
        let ys = y.to_string();
        let zs = z.to_string();
        let _ = p.action_bar(Text::mini(&st.tr(
            "protection.alert_violation",
            &[("id", &id_s), ("kind", kind), ("x", &xs), ("y", &ys), ("z", &zs)],
        )));
    }
}

fn is_hostile_mob(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    matches!(
        l.strip_prefix("minecraft:").unwrap_or(&l),
        "zombie"
            | "skeleton"
            | "creeper"
            | "spider"
            | "cave_spider"
            | "enderman"
            | "witch"
            | "slime"
            | "magma_cube"
            | "drowned"
            | "husk"
            | "stray"
            | "phantom"
            | "pillager"
            | "vindicator"
            | "evoker"
            | "ravager"
            | "blaze"
            | "ghast"
            | "wither_skeleton"
            | "hoglin"
            | "piglin_brute"
            | "warden"
            | "breeze"
            | "bogged"
    )
}
